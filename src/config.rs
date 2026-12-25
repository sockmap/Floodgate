use crate::duration;
use hyper::Uri;
use ipnet::IpNet;
use serde::Deserialize;
use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};
use thiserror::Error;

const SMALLEST_HEADER_BUFFER: usize = 8192;
const LARGEST_HEADER_BUFFER: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot parse the configuration\n{0}")]
    Parse(#[from] toml::de::Error),
    #[error("the configuration is not valid\n  - {}", .0.join("\n  - "))]
    Invalid(Vec<String>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: Server,
    pub upstream: Upstream,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub timeouts: Timeouts,
    #[serde(default)]
    pub bans: Bans,
    #[serde(default)]
    pub access: Access,
    #[serde(default)]
    pub admin: Admin,
    #[serde(default)]
    pub log: Log,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    pub listen: SocketAddr,
    pub max_connections: usize,
    pub max_connections_per_peer: usize,
    pub max_in_flight: usize,
    pub trusted_proxies: Vec<Network>,
    #[serde(deserialize_with = "duration::deserialize")]
    pub shutdown_grace: Duration,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([0, 0, 0, 0], 8080)),
            max_connections: 4096,
            max_connections_per_peer: 128,
            max_in_flight: 1024,
            trusted_proxies: Vec::new(),
            shutdown_grace: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    pub url: String,
    #[serde(default = "five_seconds", deserialize_with = "duration::deserialize")]
    pub connect_timeout: Duration,
    #[serde(default = "thirty_seconds", deserialize_with = "duration::deserialize")]
    pub response_timeout: Duration,
    #[serde(default = "sixty_seconds", deserialize_with = "duration::deserialize")]
    pub body_idle_timeout: Duration,
    #[serde(default = "four_seconds", deserialize_with = "duration::deserialize")]
    pub keep_alive: Duration,
}

impl Upstream {
    pub fn authority(&self) -> Result<String, String> {
        let uri: Uri = self
            .url
            .parse()
            .map_err(|_| format!("upstream.url \"{}\" is not a URL", self.url))?;
        if uri.scheme_str() != Some("http") {
            return Err("upstream.url must start with http://".into());
        }
        if !matches!(uri.path(), "" | "/") || uri.query().is_some() {
            return Err("upstream.url must not contain a path or a query".into());
        }
        let authority = uri.authority().ok_or("upstream.url has no host")?;
        if authority.as_str().contains('@') {
            return Err("upstream.url must not contain credentials".into());
        }
        Ok(authority.to_string())
    }
}

fn four_seconds() -> Duration {
    Duration::from_secs(4)
}

fn five_seconds() -> Duration {
    Duration::from_secs(5)
}

fn thirty_seconds() -> Duration {
    Duration::from_secs(30)
}

fn sixty_seconds() -> Duration {
    Duration::from_secs(60)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub requests_per_second: f64,
    pub burst: u32,
    pub concurrent_requests: usize,
    pub max_body_bytes: u64,
    pub max_header_bytes: usize,
    pub max_tracked_clients: usize,
    pub ipv6_prefix: u8,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            requests_per_second: 20.0,
            burst: 60,
            concurrent_requests: 32,
            max_body_bytes: 10 * 1024 * 1024,
            max_header_bytes: 16 * 1024,
            max_tracked_clients: 50_000,
            ipv6_prefix: 64,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Timeouts {
    #[serde(deserialize_with = "duration::deserialize")]
    pub headers: Duration,
    #[serde(deserialize_with = "duration::deserialize")]
    pub body_idle: Duration,
    #[serde(deserialize_with = "duration::deserialize")]
    pub body_grace: Duration,
    pub min_body_rate: u32,
    #[serde(deserialize_with = "duration::deserialize")]
    pub write_stall: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            headers: Duration::from_secs(10),
            body_idle: Duration::from_secs(15),
            body_grace: Duration::from_secs(10),
            min_body_rate: 512,
            write_stall: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bans {
    pub enabled: bool,
    pub strikes: u32,
    #[serde(deserialize_with = "duration::deserialize")]
    pub window: Duration,
    #[serde(deserialize_with = "duration::deserialize")]
    pub first: Duration,
    pub factor: f64,
    #[serde(deserialize_with = "duration::deserialize")]
    pub longest: Duration,
    #[serde(deserialize_with = "duration::deserialize")]
    pub forget_after: Duration,
    pub max_tracked: usize,
    pub drop_connections: bool,
}

impl Default for Bans {
    fn default() -> Self {
        Self {
            enabled: true,
            strikes: 50,
            window: Duration::from_secs(10),
            first: Duration::from_secs(60),
            factor: 4.0,
            longest: Duration::from_secs(86400),
            forget_after: Duration::from_secs(86400),
            max_tracked: 10_000,
            drop_connections: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Access {
    pub allow: Vec<Network>,
    pub deny: Vec<Network>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Admin {
    pub enabled: bool,
    pub listen: SocketAddr,
}

impl Default for Admin {
    fn default() -> Self {
        Self {
            enabled: true,
            listen: SocketAddr::from(([127, 0, 0, 1], 9090)),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Log {
    pub incidents: bool,
}

impl Default for Log {
    fn default() -> Self {
        Self { incidents: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Network(pub IpNet);

impl TryFrom<String> for Network {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let network = match text.parse::<IpAddr>() {
            Ok(address) => IpNet::from(address),
            Err(_) => text
                .parse::<IpNet>()
                .map_err(|_| format!("\"{text}\" is not an IP address or CIDR network"))?,
        };
        if network.addr() != network.network() {
            return Err(format!(
                "\"{text}\" has host bits set, did you mean \"{}\"?",
                network.trunc()
            ));
        }
        Ok(Self(network))
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text)?;
        let problems = config.problems();
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(ConfigError::Invalid(problems))
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        self.check_upstream(&mut problems);
        self.check_positive(&mut problems);
        self.check_durations(&mut problems);
        self.check_ranges(&mut problems);
        self.check_admin(&mut problems);
        problems
    }

    fn check_upstream(&self, problems: &mut Vec<String>) {
        match self.upstream.authority() {
            Err(problem) => problems.push(problem),
            Ok(authority) => {
                let points_at_itself = authority
                    .parse::<SocketAddr>()
                    .is_ok_and(|address| listener_covers(self.server.listen, address));
                if points_at_itself {
                    problems.push("upstream.url points back at server.listen".into());
                }
            }
        }
    }

    fn check_positive(&self, problems: &mut Vec<String>) {
        let counts = [
            ("server.max_connections", self.server.max_connections),
            (
                "server.max_connections_per_peer",
                self.server.max_connections_per_peer,
            ),
            ("server.max_in_flight", self.server.max_in_flight),
            ("limits.burst", self.limits.burst as usize),
            (
                "limits.concurrent_requests",
                self.limits.concurrent_requests,
            ),
            (
                "limits.max_tracked_clients",
                self.limits.max_tracked_clients,
            ),
            ("bans.strikes", self.bans.strikes as usize),
            ("bans.max_tracked", self.bans.max_tracked),
        ];
        for (name, value) in counts {
            if value == 0 {
                problems.push(format!("{name} must be at least 1"));
            }
        }
    }

    fn check_durations(&self, problems: &mut Vec<String>) {
        let durations = [
            ("upstream.connect_timeout", self.upstream.connect_timeout),
            ("upstream.response_timeout", self.upstream.response_timeout),
            (
                "upstream.body_idle_timeout",
                self.upstream.body_idle_timeout,
            ),
            ("timeouts.headers", self.timeouts.headers),
            ("timeouts.body_idle", self.timeouts.body_idle),
            ("timeouts.body_grace", self.timeouts.body_grace),
            ("timeouts.write_stall", self.timeouts.write_stall),
            ("bans.window", self.bans.window),
            ("bans.first", self.bans.first),
        ];
        for (name, value) in durations {
            if value.is_zero() {
                problems.push(format!("{name} must be longer than zero"));
            }
        }
        if self.bans.longest < self.bans.first {
            problems.push("bans.longest must not be shorter than bans.first".into());
        }
    }

    fn check_ranges(&self, problems: &mut Vec<String>) {
        let rate = self.limits.requests_per_second;
        if !rate.is_finite() || rate < 0.01 {
            problems.push("limits.requests_per_second must be at least 0.01".into());
        }
        if !self.bans.factor.is_finite() || self.bans.factor < 1.0 {
            problems.push("bans.factor must be at least 1".into());
        }
        if !(SMALLEST_HEADER_BUFFER..=LARGEST_HEADER_BUFFER).contains(&self.limits.max_header_bytes)
        {
            problems.push(format!(
                "limits.max_header_bytes must be between {SMALLEST_HEADER_BUFFER} and {LARGEST_HEADER_BUFFER}"
            ));
        }
        if !(16..=128).contains(&self.limits.ipv6_prefix) {
            problems.push("limits.ipv6_prefix must be between 16 and 128".into());
        }
        if self
            .server
            .trusted_proxies
            .iter()
            .any(|network| network.0.prefix_len() == 0)
        {
            problems.push(
                "server.trusted_proxies must not trust every address, any client could then forge its own"
                    .into(),
            );
        }
    }

    fn check_admin(&self, problems: &mut Vec<String>) {
        if !self.admin.enabled {
            return;
        }
        if !self.admin.listen.ip().is_loopback() {
            problems.push("admin.listen must be a loopback address such as 127.0.0.1:9090".into());
        }
        if self.admin.listen.port() != 0 && listener_covers(self.server.listen, self.admin.listen) {
            problems.push("admin.listen and server.listen use the same port".into());
        }
    }
}

fn listener_covers(listener: SocketAddr, address: SocketAddr) -> bool {
    listener.port() == address.port()
        && (listener.ip() == address.ip()
            || (listener.ip().is_unspecified() && address.ip().is_loopback()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problems(text: &str) -> Vec<String> {
        match Config::parse(text) {
            Err(ConfigError::Invalid(problems)) => problems,
            other => panic!("expected validation problems, got {other:?}"),
        }
    }

    #[test]
    fn a_single_upstream_line_is_enough() {
        let config = Config::parse("[upstream]\nurl = \"http://127.0.0.1:3000\"").unwrap();
        assert_eq!(config.upstream.authority().unwrap(), "127.0.0.1:3000");
        assert_eq!(config.limits.burst, 60);
        assert!(config.admin.listen.ip().is_loopback());
    }

    #[test]
    fn the_example_file_is_valid() {
        Config::parse(include_str!("../floodgate.example.toml")).unwrap();
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let found = problems(
            r#"
            [upstream]
            url = "https://127.0.0.1:3000/app"
            [limits]
            burst = 0
            requests_per_second = nan
            max_header_bytes = 100
            ipv6_prefix = 129
            [bans]
            first = "2h"
            longest = "1h"
            factor = 0.5
            [timeouts]
            headers = "0s"
            [admin]
            listen = "0.0.0.0:9090"
            "#,
        );
        assert_eq!(found.len(), 9, "{found:#?}");
    }

    #[test]
    fn unknown_and_misspelled_keys_are_refused() {
        let text = "[upstream]\nurl = \"http://a:1\"\n[limits]\nburts = 5";
        assert!(matches!(Config::parse(text), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn trusting_the_whole_internet_is_refused() {
        for network in ["0.0.0.0/0", "::/0"] {
            let text = format!(
                "[upstream]\nurl = \"http://a:1\"\n[server]\ntrusted_proxies = [\"{network}\"]"
            );
            assert_eq!(problems(&text).len(), 1);
        }
    }

    #[test]
    fn a_proxy_loop_is_refused() {
        let text = "[upstream]\nurl = \"http://127.0.0.1:8080\"";
        assert_eq!(
            problems(text),
            ["upstream.url points back at server.listen"]
        );
    }

    #[test]
    fn upstream_must_be_a_plain_http_origin() {
        for url in [
            "",
            "127.0.0.1:3000",
            "ftp://a",
            "http://user:pass@a",
            "http://a/b",
            "http://a?b",
        ] {
            let text = format!("[upstream]\nurl = \"{url}\"");
            assert_eq!(problems(&text).len(), 1, "{url} was accepted");
        }
    }

    #[test]
    fn networks_accept_addresses_and_reject_host_bits() {
        let parse = |text: &str| Network::try_from(text.to_string());
        assert_eq!(parse("10.0.0.1").unwrap().0.prefix_len(), 32);
        assert_eq!(parse("2001:db8::/32").unwrap().0.prefix_len(), 32);
        assert!(parse("10.0.0.1/8").unwrap_err().contains("10.0.0.0/8"));
        assert!(parse("10.0.0.0/33").is_err());
        assert!(parse("example.com").is_err());
    }
}
