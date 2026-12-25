use crate::{
    bucket::{Quota, TokenBucket},
    client::{ClientKey, listed},
    config::{Bans, Config, Network},
};
use lru::LruCache;
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::HashMap,
    net::IpAddr,
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use thiserror::Error;

const SHORTEST_RETENTION: Duration = Duration::from_secs(60);

pub struct Guard {
    policy: Policy,
    state: Mutex<State>,
}

struct Policy {
    quota: Quota,
    concurrent: usize,
    max_in_flight: usize,
    ipv6_prefix: u8,
    retention: Duration,
    bans: Bans,
    allow: Vec<Network>,
    deny: Vec<Network>,
    trusted: Vec<Network>,
}

struct State {
    clients: LruCache<ClientKey, Client>,
    active: HashMap<ClientKey, usize>,
    in_flight: usize,
    bans: HashMap<ClientKey, BanRecord>,
}

struct Client {
    bucket: TokenBucket,
    requests: u64,
    refused: u64,
    strikes: u32,
    window_start: Instant,
    last_seen: Instant,
}

#[derive(Clone)]
struct BanRecord {
    until: Instant,
    offences: u32,
    reason: BanReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BanReason {
    TooManyStrikes,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewBan {
    pub client: ClientKey,
    pub duration: Duration,
    pub offences: u32,
}

#[derive(Debug)]
pub enum Verdict {
    Admitted(Lease),
    Denied,
    Banned {
        remaining: Duration,
    },
    Overloaded,
    Crowded {
        ban: Option<NewBan>,
    },
    RateLimited {
        retry_after: Duration,
        ban: Option<NewBan>,
    },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BanRefusal {
    #[error("this address is on the allow list")]
    Allowed,
    #[error("this address is a trusted proxy, banning it would block everyone behind it")]
    TrustedProxy,
    #[error("a ban must last between one second and 366 days")]
    Duration,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientView {
    pub client: ClientKey,
    pub requests: u64,
    pub refused: u64,
    pub active: usize,
    pub tokens: f64,
    pub strikes: u32,
    pub idle_seconds: u64,
    pub banned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BanView {
    pub client: ClientKey,
    pub remaining_seconds: u64,
    pub offences: u32,
    pub reason: BanReason,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Occupancy {
    pub in_flight: usize,
    pub tracked_clients: usize,
    pub active_bans: usize,
    pub ban_records: usize,
}

pub struct Lease {
    guard: Arc<Guard>,
    client: ClientKey,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(output, "Lease({})", self.client)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.guard.state();
        state.in_flight = state.in_flight.saturating_sub(1);
        if let Some(count) = state.active.get_mut(&self.client) {
            *count -= 1;
            if *count == 0 {
                state.active.remove(&self.client);
            }
        }
    }
}

impl Guard {
    pub fn new(config: &Config) -> Arc<Self> {
        let limits = &config.limits;
        let quota = Quota {
            rate: limits.requests_per_second,
            burst: f64::from(limits.burst),
        };
        let refill = Duration::from_secs_f64(quota.burst / quota.rate);
        let capacity = NonZeroUsize::new(limits.max_tracked_clients).unwrap_or(NonZeroUsize::MIN);
        Arc::new(Self {
            policy: Policy {
                quota,
                concurrent: limits.concurrent_requests,
                max_in_flight: config.server.max_in_flight,
                ipv6_prefix: limits.ipv6_prefix,
                retention: refill.max(config.bans.window).max(SHORTEST_RETENTION),
                bans: config.bans.clone(),
                allow: config.access.allow.clone(),
                deny: config.access.deny.clone(),
                trusted: config.server.trusted_proxies.clone(),
            },
            state: Mutex::new(State {
                clients: LruCache::new(capacity),
                active: HashMap::new(),
                in_flight: 0,
                bans: HashMap::new(),
            }),
        })
    }

    pub fn key(&self, address: IpAddr) -> ClientKey {
        ClientKey::new(address, self.policy.ipv6_prefix)
    }

    pub fn denied(&self, address: IpAddr) -> bool {
        listed(&self.policy.deny, address)
    }

    pub fn trusts(&self, address: IpAddr) -> bool {
        listed(&self.policy.trusted, address)
    }

    pub fn trusted(&self) -> &[Network] {
        &self.policy.trusted
    }

    pub fn exempt(&self, address: IpAddr) -> bool {
        listed(&self.policy.allow, address)
    }

    pub fn ban_remaining(&self, address: IpAddr, now: Instant) -> Option<Duration> {
        if self.exempt(address) {
            return None;
        }
        self.state().ban_remaining(&self.key(address), now)
    }

    pub fn admit(self: &Arc<Self>, address: IpAddr, now: Instant) -> Verdict {
        if self.denied(address) {
            return Verdict::Denied;
        }
        let exempt = self.exempt(address);
        let key = self.key(address);
        let mut state = self.state();

        if !exempt && let Some(remaining) = state.ban_remaining(&key, now) {
            if let Some(client) = state.clients.get_mut(&key) {
                client.requests += 1;
                client.refused += 1;
                client.last_seen = now;
            }
            return Verdict::Banned { remaining };
        }

        let policy = &self.policy;
        let active = state.active.get(&key).copied().unwrap_or(0);
        let overloaded = state.in_flight >= policy.max_in_flight;
        let client = state
            .clients
            .get_or_insert_mut(key, || Client::new(policy.quota, now));
        client.requests += 1;
        client.last_seen = now;

        if overloaded {
            client.refused += 1;
            return Verdict::Overloaded;
        }
        if !exempt {
            if active >= policy.concurrent {
                client.refused += 1;
                let ban = self.strike(&mut state, key, address, now);
                return Verdict::Crowded { ban };
            }
            if let Err(retry_after) = client.bucket.take(policy.quota, now) {
                client.refused += 1;
                let ban = self.strike(&mut state, key, address, now);
                return Verdict::RateLimited { retry_after, ban };
            }
        }

        state.in_flight += 1;
        *state.active.entry(key).or_insert(0) += 1;
        Verdict::Admitted(Lease {
            guard: Arc::clone(self),
            client: key,
        })
    }

    pub fn report_slow(&self, address: IpAddr, now: Instant) -> Option<NewBan> {
        if self.exempt(address) {
            return None;
        }
        let key = self.key(address);
        let mut state = self.state();
        let quota = self.policy.quota;
        state
            .clients
            .get_or_insert_mut(key, || Client::new(quota, now))
            .last_seen = now;
        self.strike(&mut state, key, address, now)
    }

    pub fn ban(
        &self,
        address: IpAddr,
        duration: Duration,
        now: Instant,
    ) -> Result<NewBan, BanRefusal> {
        let key = self.key(address);
        if key.overlaps(&self.policy.allow) {
            return Err(BanRefusal::Allowed);
        }
        if key.overlaps(&self.policy.trusted) {
            return Err(BanRefusal::TrustedProxy);
        }
        if duration < Duration::from_secs(1) || duration > Duration::from_secs(366 * 86400) {
            return Err(BanRefusal::Duration);
        }
        let mut state = self.state();
        let offences = state.bans.get(&key).map_or(1, |record| record.offences);
        let ban = NewBan {
            client: key,
            duration,
            offences,
        };
        state.record_ban(ban, BanReason::Manual, self.policy.bans.max_tracked, now);
        Ok(ban)
    }

    pub fn unban(&self, address: IpAddr, now: Instant) -> Option<ClientKey> {
        let key = self.key(address);
        let mut state = self.state();
        state.ban_remaining(&key, now)?;
        state.bans.remove(&key);
        Some(key)
    }

    pub fn sweep(&self, now: Instant) {
        let mut state = self.state();
        let retention = self.policy.retention;
        while state
            .clients
            .peek_lru()
            .is_some_and(|(_, client)| now.saturating_duration_since(client.last_seen) > retention)
        {
            state.clients.pop_lru();
        }
        let forget_after = self.policy.bans.forget_after;
        state
            .bans
            .retain(|_, record| now.saturating_duration_since(record.until) <= forget_after);
    }

    pub fn occupancy(&self, now: Instant) -> Occupancy {
        let state = self.state();
        Occupancy {
            in_flight: state.in_flight,
            tracked_clients: state.clients.len(),
            active_bans: state
                .bans
                .values()
                .filter(|record| record.until > now)
                .count(),
            ban_records: state.bans.len(),
        }
    }

    pub fn busiest(&self, count: usize, now: Instant) -> Vec<ClientView> {
        let state = self.state();
        let mut ranked: Vec<(&ClientKey, &Client)> = state.clients.iter().collect();
        ranked.sort_by_key(|(_, client)| Reverse(client.requests));
        ranked
            .into_iter()
            .take(count)
            .map(|(key, client)| ClientView {
                client: *key,
                requests: client.requests,
                refused: client.refused,
                active: state.active.get(key).copied().unwrap_or(0),
                tokens: client.bucket.level(self.policy.quota, now),
                strikes: client.current_strikes(self.policy.bans.window, now),
                idle_seconds: now.saturating_duration_since(client.last_seen).as_secs(),
                banned: state.ban_remaining(key, now).is_some(),
            })
            .collect()
    }

    pub fn bans(&self, count: usize, now: Instant) -> Vec<BanView> {
        let state = self.state();
        let mut active: Vec<(&ClientKey, &BanRecord)> = state
            .bans
            .iter()
            .filter(|(_, record)| record.until > now)
            .collect();
        active.sort_by_key(|(_, record)| Reverse(record.until));
        active
            .into_iter()
            .take(count)
            .map(|(key, record)| BanView {
                client: *key,
                remaining_seconds: whole_seconds(record.until - now),
                offences: record.offences,
                reason: record.reason,
            })
            .collect()
    }

    fn strike(
        &self,
        state: &mut State,
        key: ClientKey,
        address: IpAddr,
        now: Instant,
    ) -> Option<NewBan> {
        let rules = &self.policy.bans;
        let client = state.clients.get_mut(&key)?;
        client.strikes = client.current_strikes(rules.window, now) + 1;
        if client.strikes == 1 {
            client.window_start = now;
        }
        if !rules.enabled || client.strikes < rules.strikes || self.trusts(address) {
            return None;
        }
        client.strikes = 0;
        let offences = state
            .bans
            .get(&key)
            .filter(|record| now.saturating_duration_since(record.until) <= rules.forget_after)
            .map_or(1, |record| record.offences.saturating_add(1));
        let ban = NewBan {
            client: key,
            duration: ban_duration(rules, offences),
            offences,
        };
        state.record_ban(ban, BanReason::TooManyStrikes, rules.max_tracked, now);
        Some(ban)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn ban_remaining(&self, key: &ClientKey, now: Instant) -> Option<Duration> {
        let record = self.bans.get(key)?;
        (record.until > now).then(|| record.until - now)
    }

    fn record_ban(&mut self, ban: NewBan, reason: BanReason, capacity: usize, now: Instant) {
        if self.bans.len() >= capacity && !self.bans.contains_key(&ban.client) {
            let soonest_to_end = self
                .bans
                .iter()
                .min_by_key(|(_, record)| record.until)
                .map(|(key, _)| *key);
            if let Some(key) = soonest_to_end {
                self.bans.remove(&key);
            }
        }
        self.bans.insert(
            ban.client,
            BanRecord {
                until: now + ban.duration,
                offences: ban.offences,
                reason,
            },
        );
    }
}

impl Client {
    fn new(quota: Quota, now: Instant) -> Self {
        Self {
            bucket: TokenBucket::full(quota, now),
            requests: 0,
            refused: 0,
            strikes: 0,
            window_start: now,
            last_seen: now,
        }
    }

    fn current_strikes(&self, window: Duration, now: Instant) -> u32 {
        if now.saturating_duration_since(self.window_start) > window {
            0
        } else {
            self.strikes
        }
    }
}

pub fn whole_seconds(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

fn ban_duration(rules: &Bans, offences: u32) -> Duration {
    let exponent = i32::try_from(offences.saturating_sub(1)).unwrap_or(i32::MAX);
    let seconds = rules.first.as_secs_f64() * rules.factor.powi(exponent);
    Duration::from_secs_f64(seconds.min(rules.longest.as_secs_f64()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard(extra: &str) -> Arc<Guard> {
        let text = format!(
            r#"
            upstream.url = "http://127.0.0.1:1"
            bans.window = "10s"
            bans.first = "60s"
            bans.factor = 2
            bans.longest = "200s"
            bans.forget_after = "1h"
            {extra}
            "#
        );
        Guard::new(&Config::parse(&text).unwrap())
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn numbered(index: u32) -> IpAddr {
        IpAddr::from((0x0A00_0000 + index).to_be_bytes())
    }

    fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    fn earn_ban(guard: &Arc<Guard>, address: IpAddr, now: Instant) -> NewBan {
        for _ in 0..1000 {
            if let Verdict::RateLimited { ban: Some(ban), .. } = guard.admit(address, now) {
                return ban;
            }
        }
        panic!("no ban after 1000 requests");
    }

    #[test]
    fn one_noisy_client_does_not_affect_another() {
        let guard = guard("limits.burst = 5\nlimits.requests_per_second = 1");
        let now = Instant::now();
        let admitted = (0..50)
            .filter(|_| matches!(guard.admit(ip("1.1.1.1"), now), Verdict::Admitted(_)))
            .count();
        assert_eq!(admitted, 5);
        assert!(matches!(
            guard.admit(ip("2.2.2.2"), now),
            Verdict::Admitted(_)
        ));
    }

    #[test]
    fn concurrency_is_released_when_the_lease_ends() {
        let guard = guard("limits.concurrent_requests = 2");
        let now = Instant::now();
        let first = guard.admit(ip("1.1.1.1"), now);
        let second = guard.admit(ip("1.1.1.1"), now);
        assert!(matches!(
            guard.admit(ip("1.1.1.1"), now),
            Verdict::Crowded { .. }
        ));
        assert_eq!(guard.occupancy(now).in_flight, 2);
        drop(first);
        assert!(matches!(
            guard.admit(ip("1.1.1.1"), now),
            Verdict::Admitted(_)
        ));
        drop(second);
        assert_eq!(guard.occupancy(now).in_flight, 0);
        assert!(guard.state().active.is_empty());
    }

    #[test]
    fn the_global_cap_applies_to_everyone() {
        let guard = guard("server.max_in_flight = 1\naccess.allow = [\"9.9.9.9\"]");
        let now = Instant::now();
        let held = guard.admit(ip("1.1.1.1"), now);
        assert!(matches!(
            guard.admit(ip("2.2.2.2"), now),
            Verdict::Overloaded
        ));
        assert!(matches!(
            guard.admit(ip("9.9.9.9"), now),
            Verdict::Overloaded
        ));
        drop(held);
        assert!(matches!(
            guard.admit(ip("2.2.2.2"), now),
            Verdict::Admitted(_)
        ));
    }

    #[test]
    fn bans_escalate_reach_the_ceiling_and_are_forgotten() {
        let guard = guard("bans.strikes = 3\nlimits.burst = 1");
        let address = ip("1.1.1.1");
        let mut now = Instant::now();
        for expected in [60, 120, 200, 200] {
            let ban = earn_ban(&guard, address, now);
            assert_eq!(ban.duration, seconds(expected));
            assert!(matches!(guard.admit(address, now), Verdict::Banned { .. }));
            now += seconds(expected);
            assert!(!matches!(guard.admit(address, now), Verdict::Banned { .. }));
        }
        now += seconds(3601);
        assert_eq!(earn_ban(&guard, address, now).offences, 1);
    }

    #[test]
    fn strikes_spread_over_time_do_not_add_up() {
        let guard = guard("bans.strikes = 3\nlimits.burst = 1\nlimits.requests_per_second = 0.01");
        let mut now = Instant::now();
        drop(guard.admit(ip("1.1.1.1"), now));
        for _ in 0..20 {
            now += seconds(6);
            let verdict = guard.admit(ip("1.1.1.1"), now);
            assert!(!matches!(
                verdict,
                Verdict::RateLimited { ban: Some(_), .. }
            ));
        }
    }

    #[test]
    fn the_client_table_never_exceeds_its_capacity() {
        let guard = guard("limits.max_tracked_clients = 100");
        let now = Instant::now();
        for index in 0..10_000 {
            drop(guard.admit(numbered(index), now));
        }
        assert_eq!(guard.occupancy(now).tracked_clients, 100);
        assert!(guard.state().active.is_empty());
    }

    #[test]
    fn churning_the_client_table_does_not_lift_a_ban_or_a_concurrency_cap() {
        let guard = guard(
            "limits.max_tracked_clients = 10\nlimits.concurrent_requests = 1\nbans.strikes = 2\nlimits.burst = 1",
        );
        let now = Instant::now();
        earn_ban(&guard, ip("1.1.1.1"), now);
        let held = guard.admit(ip("2.2.2.2"), now);
        assert!(matches!(held, Verdict::Admitted(_)));
        for index in 0..1000 {
            drop(guard.admit(numbered(index), now));
        }
        assert!(matches!(
            guard.admit(ip("1.1.1.1"), now),
            Verdict::Banned { .. }
        ));
        assert!(matches!(
            guard.admit(ip("2.2.2.2"), now),
            Verdict::Crowded { .. }
        ));
    }

    #[test]
    fn the_ban_table_is_bounded_and_keeps_the_longest_bans() {
        let guard = guard("bans.max_tracked = 5");
        let now = Instant::now();
        guard.ban(ip("1.1.1.1"), seconds(86400), now).unwrap();
        for index in 0..50 {
            guard.ban(numbered(index), seconds(60), now).unwrap();
        }
        assert_eq!(guard.occupancy(now).ban_records, 5);
        assert!(guard.ban_remaining(ip("1.1.1.1"), now).is_some());
    }

    #[test]
    fn sweeping_drops_idle_clients_and_old_bans() {
        let guard = guard("");
        let now = Instant::now();
        drop(guard.admit(ip("1.1.1.1"), now));
        guard.ban(ip("2.2.2.2"), seconds(60), now).unwrap();
        drop(guard.admit(ip("3.3.3.3"), now + seconds(50)));
        guard.sweep(now + seconds(70));
        let occupancy = guard.occupancy(now + seconds(70));
        assert_eq!(occupancy.tracked_clients, 1);
        assert_eq!((occupancy.active_bans, occupancy.ban_records), (0, 1));
        guard.sweep(now + seconds(60 + 3601));
        assert_eq!(guard.occupancy(now).ban_records, 0);
    }

    #[test]
    fn allow_and_deny_lists_are_respected() {
        let guard = guard(
            "access.allow = [\"10.0.0.0/8\"]\naccess.deny = [\"10.6.6.6\", \"2001:db8::/32\"]\nlimits.burst = 1\nbans.strikes = 1",
        );
        let now = Instant::now();
        for _ in 0..100 {
            assert!(matches!(
                guard.admit(ip("10.0.0.1"), now),
                Verdict::Admitted(_)
            ));
        }
        assert!(matches!(guard.admit(ip("10.6.6.6"), now), Verdict::Denied));
        assert!(matches!(
            guard.admit(ip("2001:db8::1"), now),
            Verdict::Denied
        ));
        assert_eq!(
            guard.ban(ip("10.0.0.1"), seconds(60), now),
            Err(BanRefusal::Allowed)
        );
        assert!(guard.report_slow(ip("10.0.0.1"), now).is_none());
    }

    #[test]
    fn a_trusted_proxy_is_limited_but_never_banned() {
        let guard =
            guard("server.trusted_proxies = [\"10.0.0.1\"]\nlimits.burst = 1\nbans.strikes = 1");
        let now = Instant::now();
        drop(guard.admit(ip("10.0.0.1"), now));
        for _ in 0..20 {
            let verdict = guard.admit(ip("10.0.0.1"), now);
            assert!(matches!(verdict, Verdict::RateLimited { ban: None, .. }));
        }
        assert_eq!(
            guard.ban(ip("10.0.0.1"), seconds(60), now),
            Err(BanRefusal::TrustedProxy)
        );
    }

    #[test]
    fn manual_bans_can_be_lifted_and_have_sane_lengths() {
        let guard = guard("");
        let now = Instant::now();
        let address = ip("1.1.1.1");
        for length in [Duration::ZERO, seconds(367 * 86400)] {
            assert_eq!(guard.ban(address, length, now), Err(BanRefusal::Duration));
        }
        guard.ban(address, seconds(60), now).unwrap();
        assert_eq!(guard.bans(10, now).len(), 1);
        assert!(guard.unban(address, now).is_some());
        assert!(guard.unban(address, now).is_none());
        assert!(matches!(guard.admit(address, now), Verdict::Admitted(_)));
    }

    #[test]
    fn slow_connections_lead_to_a_ban() {
        let guard = guard("bans.strikes = 3");
        let now = Instant::now();
        assert!(guard.report_slow(ip("1.1.1.1"), now).is_none());
        assert!(guard.report_slow(ip("1.1.1.1"), now).is_none());
        assert!(guard.report_slow(ip("1.1.1.1"), now).is_some());
    }

    #[test]
    fn retry_after_rounds_up() {
        assert_eq!(whole_seconds(Duration::from_millis(1)), 1);
        assert_eq!(whole_seconds(seconds(2)), 2);
        assert_eq!(whole_seconds(Duration::ZERO), 0);
    }
}
