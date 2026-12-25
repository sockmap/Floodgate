use serde::Serialize;
use std::{
    collections::VecDeque,
    fmt::Write,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

pub const HISTORY_SECONDS: usize = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Forwarded,
    RateLimited,
    Crowded,
    Overloaded,
    Banned,
    Denied,
    BadRequest,
    SlowBody,
    BodyTooLarge,
    UpstreamFailed,
    Abandoned,
}

const OUTCOMES: [(Outcome, &str); 11] = [
    (Outcome::Forwarded, "forwarded"),
    (Outcome::RateLimited, "rate_limited"),
    (Outcome::Crowded, "concurrency_limited"),
    (Outcome::Overloaded, "overloaded"),
    (Outcome::Banned, "banned"),
    (Outcome::Denied, "denied"),
    (Outcome::BadRequest, "bad_request"),
    (Outcome::SlowBody, "slow_body"),
    (Outcome::BodyTooLarge, "body_too_large"),
    (Outcome::UpstreamFailed, "upstream_failed"),
    (Outcome::Abandoned, "abandoned"),
];

#[derive(Default)]
pub struct Metrics {
    outcomes: [AtomicU64; OUTCOMES.len()],
    pub connections_accepted: AtomicU64,
    pub connections_refused: AtomicU64,
    pub connections_open: AtomicU64,
    pub slow_headers: AtomicU64,
    pub slow_readers: AtomicU64,
    pub bans_issued: AtomicU64,
    pub bytes_received: AtomicU64,
    pub bytes_sent: AtomicU64,
    history: Mutex<History>,
}

#[derive(Default)]
struct History {
    samples: VecDeque<Sample>,
    previous: Sample,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub passed: u64,
    pub limited: u64,
    pub blocked: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Totals {
    pub forwarded: u64,
    pub rate_limited: u64,
    pub concurrency_limited: u64,
    pub overloaded: u64,
    pub banned: u64,
    pub denied: u64,
    pub bad_request: u64,
    pub slow_body: u64,
    pub body_too_large: u64,
    pub upstream_failed: u64,
    pub abandoned: u64,
    pub connections_accepted: u64,
    pub connections_refused: u64,
    pub connections_open: u64,
    pub slow_headers: u64,
    pub slow_readers: u64,
    pub bans_issued: u64,
    pub bytes_received: u64,
    pub bytes_sent: u64,
}

impl Metrics {
    pub fn count(&self, outcome: Outcome) -> u64 {
        self.outcomes[outcome as usize].load(Relaxed)
    }

    pub fn track(self: &Arc<Self>) -> OutcomeRecorder {
        OutcomeRecorder {
            metrics: Arc::clone(self),
            outcome: Outcome::Abandoned,
        }
    }

    pub fn sample(&self) {
        let current = self.cumulative();
        let mut history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = std::mem::replace(&mut history.previous, current);
        if history.samples.len() == HISTORY_SECONDS {
            history.samples.pop_front();
        }
        history.samples.push_back(Sample {
            passed: current.passed - previous.passed,
            limited: current.limited - previous.limited,
            blocked: current.blocked - previous.blocked,
            failed: current.failed - previous.failed,
        });
    }

    pub fn history(&self) -> Vec<Sample> {
        let history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        history.samples.iter().copied().collect()
    }

    pub fn totals(&self) -> Totals {
        Totals {
            forwarded: self.count(Outcome::Forwarded),
            rate_limited: self.count(Outcome::RateLimited),
            concurrency_limited: self.count(Outcome::Crowded),
            overloaded: self.count(Outcome::Overloaded),
            banned: self.count(Outcome::Banned),
            denied: self.count(Outcome::Denied),
            bad_request: self.count(Outcome::BadRequest),
            slow_body: self.count(Outcome::SlowBody),
            body_too_large: self.count(Outcome::BodyTooLarge),
            upstream_failed: self.count(Outcome::UpstreamFailed),
            abandoned: self.count(Outcome::Abandoned),
            connections_accepted: self.connections_accepted.load(Relaxed),
            connections_refused: self.connections_refused.load(Relaxed),
            connections_open: self.connections_open.load(Relaxed),
            slow_headers: self.slow_headers.load(Relaxed),
            slow_readers: self.slow_readers.load(Relaxed),
            bans_issued: self.bans_issued.load(Relaxed),
            bytes_received: self.bytes_received.load(Relaxed),
            bytes_sent: self.bytes_sent.load(Relaxed),
        }
    }

    pub fn prometheus(&self, gauges: &[(&str, u64)]) -> String {
        let mut text = String::from("# TYPE floodgate_requests_total counter\n");
        for (outcome, name) in OUTCOMES {
            let value = self.count(outcome);
            let _ = writeln!(
                text,
                "floodgate_requests_total{{outcome=\"{name}\"}} {value}"
            );
        }
        let counters = [
            ("connections_accepted", &self.connections_accepted),
            ("connections_refused", &self.connections_refused),
            ("slow_headers", &self.slow_headers),
            ("slow_readers", &self.slow_readers),
            ("bans_issued", &self.bans_issued),
            ("received_bytes", &self.bytes_received),
            ("sent_bytes", &self.bytes_sent),
        ];
        for (name, value) in counters {
            let value = value.load(Relaxed);
            let _ = writeln!(
                text,
                "# TYPE floodgate_{name}_total counter\nfloodgate_{name}_total {value}"
            );
        }
        let open = self.connections_open.load(Relaxed);
        for (name, value) in gauges.iter().copied().chain([("connections_open", open)]) {
            let _ = writeln!(
                text,
                "# TYPE floodgate_{name} gauge\nfloodgate_{name} {value}"
            );
        }
        text
    }

    fn cumulative(&self) -> Sample {
        let sum = |outcomes: &[Outcome]| outcomes.iter().map(|outcome| self.count(*outcome)).sum();
        Sample {
            passed: sum(&[Outcome::Forwarded]),
            limited: sum(&[Outcome::RateLimited, Outcome::Crowded, Outcome::Overloaded]),
            blocked: sum(&[Outcome::Banned, Outcome::Denied]),
            failed: sum(&[
                Outcome::BadRequest,
                Outcome::SlowBody,
                Outcome::BodyTooLarge,
                Outcome::UpstreamFailed,
                Outcome::Abandoned,
            ]),
        }
    }
}

pub struct OutcomeRecorder {
    metrics: Arc<Metrics>,
    outcome: Outcome,
}

impl OutcomeRecorder {
    pub fn finish(mut self, outcome: Outcome) {
        self.outcome = outcome;
    }
}

impl Drop for OutcomeRecorder {
    fn drop(&mut self) {
        self.metrics.outcomes[self.outcome as usize].fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_outcome_has_its_own_slot() {
        for (index, (outcome, _)) in OUTCOMES.iter().enumerate() {
            assert_eq!(*outcome as usize, index);
        }
    }

    #[test]
    fn a_request_that_is_dropped_counts_as_abandoned() {
        let metrics = Arc::new(Metrics::default());
        drop(metrics.track());
        metrics.track().finish(Outcome::Forwarded);
        assert_eq!(metrics.count(Outcome::Abandoned), 1);
        assert_eq!(metrics.count(Outcome::Forwarded), 1);
    }

    #[test]
    fn history_holds_differences_and_is_bounded() {
        let metrics = Arc::new(Metrics::default());
        metrics.track().finish(Outcome::Forwarded);
        metrics.track().finish(Outcome::Banned);
        metrics.sample();
        metrics.track().finish(Outcome::Overloaded);
        metrics.sample();
        let history = metrics.history();
        assert_eq!((history[0].passed, history[0].blocked), (1, 1));
        assert_eq!((history[1].passed, history[1].limited), (0, 1));
        for _ in 0..500 {
            metrics.sample();
        }
        assert_eq!(metrics.history().len(), HISTORY_SECONDS);
    }
}
