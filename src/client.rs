use crate::config::Network;
use hyper::{HeaderMap, header::HeaderName};
use ipnet::IpNet;
use serde::{Serialize, Serializer};
use std::{
    fmt,
    net::{IpAddr, SocketAddr},
};

pub const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientKey(IpNet);

impl ClientKey {
    pub fn new(address: IpAddr, ipv6_prefix: u8) -> Self {
        let address = address.to_canonical();
        let prefix = match address {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => ipv6_prefix.min(128),
        };
        Self(IpNet::new_assert(address, prefix).trunc())
    }

    pub fn covers_exactly(&self, network: &IpNet) -> bool {
        self.0 == network.trunc()
    }

    pub fn overlaps(&self, networks: &[Network]) -> bool {
        networks
            .iter()
            .any(|network| network.0.contains(&self.0) || self.0.contains(&network.0))
    }
}

impl fmt::Display for ClientKey {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.prefix_len() == self.0.max_prefix_len() {
            self.0.addr().fmt(output)
        } else {
            self.0.fmt(output)
        }
    }
}

impl Serialize for ClientKey {
    fn serialize<S: Serializer>(&self, target: S) -> Result<S::Ok, S::Error> {
        target.collect_str(self)
    }
}

pub fn listed(networks: &[Network], address: IpAddr) -> bool {
    let address = address.to_canonical();
    networks.iter().any(|network| network.0.contains(&address))
}

pub fn resolve(peer: IpAddr, headers: &HeaderMap, trusted: &[Network]) -> IpAddr {
    let mut nearest = peer.to_canonical();
    if !listed(trusted, nearest) {
        return nearest;
    }
    for value in headers.get_all(FORWARDED_FOR).iter().rev() {
        let Ok(text) = value.to_str() else {
            return nearest;
        };
        for entry in text.rsplit(',') {
            let Some(address) = parse_hop(entry) else {
                return nearest;
            };
            nearest = address;
            if !listed(trusted, nearest) {
                return nearest;
            }
        }
    }
    nearest
}

fn parse_hop(entry: &str) -> Option<IpAddr> {
    let entry = entry.trim();
    let bare = entry
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(entry);
    bare.parse::<IpAddr>()
        .ok()
        .or_else(|| entry.parse::<SocketAddr>().ok().map(|socket| socket.ip()))
        .map(|address| address.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    fn networks(list: &[&str]) -> Vec<Network> {
        list.iter()
            .map(|text| Network::try_from(text.to_string()).unwrap())
            .collect()
    }

    fn resolved(peer: &str, values: &[&str], trusted: &[&str]) -> String {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(FORWARDED_FOR, HeaderValue::from_str(value).unwrap());
        }
        resolve(peer.parse().unwrap(), &headers, &networks(trusted)).to_string()
    }

    #[test]
    fn untrusted_peers_cannot_choose_their_address() {
        assert_eq!(resolved("198.51.100.7", &["1.1.1.1"], &[]), "198.51.100.7");
        assert_eq!(
            resolved("198.51.100.7", &["1.1.1.1"], &["10.0.0.0/8"]),
            "198.51.100.7"
        );
    }

    #[test]
    fn the_hop_reported_by_the_trusted_proxy_wins_over_forged_ones() {
        assert_eq!(
            resolved("10.0.0.1", &["1.1.1.1, 198.51.100.7"], &["10.0.0.0/8"]),
            "198.51.100.7"
        );
        assert_eq!(
            resolved("10.0.0.1", &["1.1.1.1", "198.51.100.7"], &["10.0.0.0/8"]),
            "198.51.100.7"
        );
    }

    #[test]
    fn chained_trusted_proxies_are_skipped() {
        assert_eq!(
            resolved(
                "10.0.0.1",
                &["6.6.6.6, 198.51.100.7, 10.0.0.9"],
                &["10.0.0.0/8"]
            ),
            "198.51.100.7"
        );
        assert_eq!(
            resolved("10.0.0.1", &["10.0.0.3, 10.0.0.2"], &["10.0.0.0/8"]),
            "10.0.0.3"
        );
    }

    #[test]
    fn a_malformed_hop_stops_the_walk_at_the_last_verified_address() {
        for garbage in ["", "unknown", "1.2.3", "8.8.8.8, <script>", "8.8.8.8,"] {
            assert_eq!(
                resolved("10.0.0.1", &[garbage], &["10.0.0.0/8"]),
                "10.0.0.1"
            );
        }
    }

    #[test]
    fn ports_brackets_and_mapped_addresses_are_understood() {
        let trusted = ["10.0.0.0/8"];
        assert_eq!(resolved("10.0.0.1", &["9.9.9.9:443"], &trusted), "9.9.9.9");
        assert_eq!(
            resolved("10.0.0.1", &["[2001:db8::1]:80"], &trusted),
            "2001:db8::1"
        );
        assert_eq!(
            resolved("10.0.0.1", &["[2001:db8::1]"], &trusted),
            "2001:db8::1"
        );
        assert_eq!(
            resolved("::ffff:10.0.0.1", &["9.9.9.9"], &trusted),
            "9.9.9.9"
        );
    }

    #[test]
    fn an_ipv6_network_counts_as_one_client() {
        let key = |text: &str| ClientKey::new(text.parse().unwrap(), 64);
        assert_eq!(key("2001:db8::1"), key("2001:db8::ffff:1"));
        assert_ne!(key("2001:db8::1"), key("2001:db8:0:1::1"));
        assert_eq!(key("::ffff:1.2.3.4"), key("1.2.3.4"));
        assert_eq!(key("2001:db8::1").to_string(), "2001:db8::/64");
        assert_eq!(key("1.2.3.4").to_string(), "1.2.3.4");
    }

    #[test]
    fn overlap_works_in_both_directions() {
        let key = ClientKey::new("2001:db8::1".parse().unwrap(), 64);
        assert!(key.overlaps(&networks(&["2001:db8::/32"])));
        assert!(key.overlaps(&networks(&["2001:db8::5"])));
        assert!(!key.overlaps(&networks(&["10.0.0.0/8"])));
    }
}
