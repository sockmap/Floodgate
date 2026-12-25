use crate::client::FORWARDED_FOR;
use hyper::{
    HeaderMap,
    header::{
        CONNECTION, EXPECT, FORWARDED, HOST, HeaderName, HeaderValue, PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
    },
};
use std::net::IpAddr;

const REAL_IP: HeaderName = HeaderName::from_static("x-real-ip");
const FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
const KEEP_ALIVE: HeaderName = HeaderName::from_static("keep-alive");
const PROXY_CONNECTION: HeaderName = HeaderName::from_static("proxy-connection");

const HOP_BY_HOP: [HeaderName; 9] = [
    CONNECTION,
    KEEP_ALIVE,
    PROXY_CONNECTION,
    PROXY_AUTHENTICATE,
    PROXY_AUTHORIZATION,
    TE,
    TRAILER,
    TRANSFER_ENCODING,
    UPGRADE,
];

const ADDRESSING: [HeaderName; 5] = [
    FORWARDED,
    FORWARDED_FOR,
    FORWARDED_HOST,
    FORWARDED_PROTO,
    REAL_IP,
];

pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse().ok())
        .filter(|name| *name != HOST)
        .collect();
    for name in named.iter().chain(&HOP_BY_HOP) {
        headers.remove(name);
    }
}

pub fn prepare_for_upstream(headers: &mut HeaderMap, client: IpAddr, behind_trusted_proxy: bool) {
    strip_hop_by_hop(headers);
    headers.remove(EXPECT);
    let scheme = behind_trusted_proxy
        .then(|| headers.get(FORWARDED_PROTO))
        .flatten()
        .filter(|value| matches!(value.as_bytes(), b"http" | b"https"))
        .cloned()
        .unwrap_or(HeaderValue::from_static("http"));
    let forwarded_host = behind_trusted_proxy
        .then(|| headers.get(FORWARDED_HOST).cloned())
        .flatten()
        .or_else(|| headers.get(HOST).cloned());

    remove_addressing(headers);

    if let Ok(address) = HeaderValue::from_str(&client.to_string()) {
        headers.insert(FORWARDED_FOR, address.clone());
        headers.insert(REAL_IP, address);
    }
    headers.insert(FORWARDED_PROTO, scheme);
    if let Some(host) = forwarded_host {
        headers.insert(FORWARDED_HOST, host);
    }
}

fn remove_addressing(headers: &mut HeaderMap) {
    let disguised: Vec<HeaderName> = headers
        .keys()
        .filter(|name| {
            let normal = name.as_str().replace('_', "-");
            ADDRESSING.iter().any(|managed| managed.as_str() == normal)
        })
        .cloned()
        .collect();
    for name in disguised {
        headers.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(
                name.parse::<HeaderName>().unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    #[test]
    fn headers_named_by_connection_are_removed_but_host_stays() {
        let mut map = headers(&[
            ("connection", "close, X-Secret, host"),
            ("x-secret", "1"),
            ("host", "a"),
            ("transfer-encoding", "chunked"),
            ("accept", "*/*"),
        ]);
        strip_hop_by_hop(&mut map);
        let left: Vec<&str> = map.keys().map(HeaderName::as_str).collect();
        assert_eq!(left, ["host", "accept"]);
    }

    #[test]
    fn a_direct_client_cannot_influence_addressing_headers() {
        let mut map = headers(&[
            ("host", "shop.test"),
            ("x-forwarded-for", "1.1.1.1"),
            ("x-forwarded-for", "2.2.2.2"),
            ("x_forwarded_for", "3.3.3.3"),
            ("x-real_ip", "3.3.3.3"),
            ("forwarded", "for=4.4.4.4"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "evil.test"),
        ]);
        prepare_for_upstream(&mut map, "9.9.9.9".parse().unwrap(), false);
        assert_eq!(
            map,
            headers(&[
                ("host", "shop.test"),
                ("x-forwarded-for", "9.9.9.9"),
                ("x-real-ip", "9.9.9.9"),
                ("x-forwarded-proto", "http"),
                ("x-forwarded-host", "shop.test"),
            ])
        );
    }

    #[test]
    fn a_trusted_proxy_may_report_the_scheme_and_host() {
        let mut map = headers(&[
            ("host", "internal"),
            ("x-forwarded-proto", "https"),
            ("x-forwarded-host", "shop.test"),
        ]);
        prepare_for_upstream(&mut map, "9.9.9.9".parse().unwrap(), true);
        assert_eq!(map["x-forwarded-proto"], "https");
        assert_eq!(map["x-forwarded-host"], "shop.test");
    }
}
