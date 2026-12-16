use std::net::IpAddr;

use axum::http::HeaderValue;

use super::*;
use foxden_core::IpNetwork;

fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for &(name, value) in pairs {
        map.append(name, HeaderValue::from_static(value));
    }
    map
}

fn peer(text: &str) -> Option<SocketAddr> {
    Some(text.parse().unwrap())
}

fn proxies(addresses: &[&str]) -> KnownProxies {
    let addresses = addresses
        .iter()
        .map(|text| text.parse::<IpAddr>().unwrap())
        .collect();
    KnownProxies::from_parts(addresses, Vec::new())
}

#[test]
fn endpoints_parse_like_dotnet() {
    assert_eq!(parse_endpoint("1.2.3.4"), peer("1.2.3.4:0"));
    assert_eq!(parse_endpoint("1.2.3.4:81"), peer("1.2.3.4:81"));
    assert_eq!(parse_endpoint("::1"), peer("[::1]:0"));
    assert_eq!(parse_endpoint("[::1]"), peer("[::1]:0"));
    assert_eq!(parse_endpoint("[::1]:81"), peer("[::1]:81"));
    assert_eq!(parse_endpoint("1.2.3.4:"), None);
    assert_eq!(parse_endpoint("1.2.3.4:99999"), None);
    assert_eq!(parse_endpoint("unknown"), None);
}

#[test]
fn values_split_on_commas_outside_quotes() {
    let map = headers(&[
        (FORWARDED_FOR, " 1.1.1.1 ,, \"2.2.2.2\""),
        (FORWARDED_FOR, "3.3.3.3"),
        (FORWARDED_HOST, "\"a,b\""),
    ]);
    assert_eq!(
        comma_separated_values(&map, FORWARDED_FOR),
        ["1.1.1.1", "2.2.2.2", "3.3.3.3"]
    );
    assert_eq!(comma_separated_values(&map, FORWARDED_HOST), ["a,b"]);
}

#[test]
fn hosts_validate_like_aspnet() {
    for host in [
        "example.com",
        "example.com:8443",
        "[::1]",
        "[::1]:80",
        "a_b~c",
    ] {
        assert!(valid_host(host), "{host}");
    }
    for host in [
        ":80",
        "example.com:",
        "exa mple.com",
        "[::1",
        "[:]",
        "[::1]x",
    ] {
        assert!(!valid_host(host), "{host}");
    }
}

#[test]
fn a_known_proxy_forwards_the_client() {
    let map = headers(&[
        (FORWARDED_FOR, "203.0.113.9"),
        (FORWARDED_PROTO, "https"),
        (FORWARDED_HOST, "media.example"),
    ]);
    let forwarded =
        Forwarded::from_headers(&map, peer("10.0.0.2:5000"), &proxies(&["10.0.0.2"]), None);
    assert_eq!(forwarded.remote, peer("203.0.113.9:0"));
    assert_eq!(forwarded.scheme.as_deref(), Some("https"));
    assert_eq!(forwarded.host.as_deref(), Some("media.example"));
}

#[test]
fn an_unknown_sender_is_ignored() {
    let map = headers(&[(FORWARDED_FOR, "203.0.113.9")]);
    let forwarded =
        Forwarded::from_headers(&map, peer("10.0.0.3:5000"), &proxies(&["10.0.0.2"]), None);
    assert_eq!(forwarded, Forwarded::default());
}

#[test]
fn chains_stop_at_the_first_untrusted_hop() {
    // client, spoofed by the client, then two trusted proxies.
    let map = headers(&[(FORWARDED_FOR, "6.6.6.6, 203.0.113.9, 10.0.0.1")]);
    let known = KnownProxies::from_parts(Vec::new(), vec![IpNetwork::parse("10.0.0.0/8").unwrap()]);
    let forwarded = Forwarded::from_headers(&map, peer("10.0.0.2:1"), &known, None);
    assert_eq!(forwarded.remote, peer("203.0.113.9:0"));
}

#[test]
fn a_socket_peer_trusts_the_last_hop_only() {
    let map = headers(&[(FORWARDED_FOR, "6.6.6.6, 203.0.113.9")]);
    let forwarded = Forwarded::from_headers(&map, None, &KnownProxies::default(), Some(1));
    assert_eq!(forwarded.remote, peer("203.0.113.9:0"));
}

#[test]
fn an_unparsable_address_stops_but_keeps_earlier_hops() {
    let map = headers(&[
        (FORWARDED_FOR, "junk, 203.0.113.9"),
        (FORWARDED_PROTO, "http, https"),
    ]);
    let forwarded = Forwarded::from_headers(&map, None, &proxies(&["203.0.113.9"]), None);
    assert_eq!(forwarded.remote, peer("203.0.113.9:0"));
    assert_eq!(forwarded.scheme.as_deref(), Some("https"));
}

#[test]
fn invalid_schemes_are_skipped() {
    let map = headers(&[(FORWARDED_PROTO, "ht tp")]);
    let forwarded = Forwarded::from_headers(&map, None, &KnownProxies::default(), Some(1));
    assert_eq!(forwarded, Forwarded::default());
}
