//! Requests to the public internet only: URLs from media metadata (NFO
//! image links) are written by whoever made the files, and must not reach
//! the server's own machine or network (the database, the *arr managers,
//! a router's admin page).
//!
//! The check covers each address a name resolves to (a resolver that
//! drops the others), addresses written into the URL, and every
//! redirect.

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;

use reqwest::Url;
use reqwest::dns::Addrs;
use reqwest::dns::Name;
use reqwest::dns::Resolve;
use reqwest::dns::Resolving;
use reqwest::redirect;

/// How many redirects one request may follow.
const MAX_REDIRECTS: usize = 10;

/// A resolver keeping the public addresses of a name; a name with none
/// fails.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PublicResolver;

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|address| is_public(address.ip())).collect();
            if public.is_empty() {
                return Err(format!("{host} has no public address").into());
            }
            let addresses: Addrs = Box::new(public.into_iter());
            Ok(addresses)
        })
    }
}

/// Whether `url` may be requested: HTTP or HTTPS, and a public address
/// when the host is written as one.
///
/// # Errors
/// Why it may not.
pub(crate) fn check_url(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{} URLs are not fetched", url.scheme()));
    }
    let host = url.host_str().unwrap_or_default();
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    match literal.parse::<IpAddr>() {
        Ok(address) if !is_public(address) => Err(format!("{host} is not a public address")),
        _ => Ok(()),
    }
}

/// Follows up to [`MAX_REDIRECTS`] redirects that pass [`check_url`].
pub(crate) fn redirect_policy() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        match check_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(why) => attempt.error(why),
        }
    })
}

/// Whether `address` is on the public internet: not loopback, private,
/// link-local, site-local, shared (carrier NAT), multicast, documentation,
/// discard-only, reserved or unspecified, nor a tunnel (6to4, Teredo,
/// NAT64) that may lead to one.
#[must_use]
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    let special = address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || address.is_documentation()
        || a == 0
        // 100.64.0.0/10, shared address space.
        || (a == 100 && (64..128).contains(&b))
        // 192.0.0.0/24, protocol assignments.
        || (a == 192 && b == 0 && c == 0)
        // 192.88.99.0/24, the old 6to4 relays.
        || (a == 192 && b == 88 && c == 99)
        // 198.18.0.0/15, benchmarking.
        || (a == 198 && (b == 18 || b == 19))
        // 240.0.0.0/4, reserved.
        || a >= 240;
    !special
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    let first = segments[0];
    // 2002::/16, 6to4: the IPv4 address in bits 16 to 48 decides.
    if first == 0x2002 {
        let embedded = Ipv4Addr::from((u32::from(segments[1]) << 16) | u32::from(segments[2]));
        return is_public_v4(embedded);
    }
    let special = address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        // fc00::/7, unique local.
        || (first & 0xfe00) == 0xfc00
        // fe80::/10, link-local.
        || (first & 0xffc0) == 0xfe80
        // fec0::/10, site-local (deprecated, still routed inside sites).
        || (first & 0xffc0) == 0xfec0
        // 2001:db8::/32, documentation.
        || (first == 0x2001 && segments[1] == 0x0db8)
        // 2001::/32, Teredo: it tunnels to an IPv4 address of any kind.
        || (first == 0x2001 && segments[1] == 0)
        // 100::/64, discard-only.
        || (first == 0x0100 && segments[1..4].iter().all(|segment| *segment == 0))
        // 64:ff9b::/96 and 64:ff9b:1::/48, NAT64: the IPv4 address
        // inside decides, and may be private.
        || first == 0x0064
        // ::/96, IPv4-compatible (deprecated).
        || segments[..6].iter().all(|segment| *segment == 0);
    !special
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_and_special_addresses_are_not_public() {
        for address in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "64:ff9b::7f00:1",
            "192.88.99.1",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "2002:a00:1::",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001::1",
            "fec0::1",
            "feff::1",
            "100::1",
            "100::ffff:ffff:ffff:ffff",
        ] {
            let parsed: IpAddr = address.parse().expect("an address");
            assert!(!is_public(parsed), "{address}");
        }
        for address in [
            "93.184.216.34",
            "1.1.1.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "2002:101:101::1",
            "2001:4860:4860::8888",
            "100:0:0:1::1",
            "192.88.98.1",
        ] {
            let parsed: IpAddr = address.parse().expect("an address");
            assert!(is_public(parsed), "{address}");
        }
    }

    #[test]
    fn urls_need_http_and_a_public_literal() {
        let check = |text: &str| check_url(&Url::parse(text).expect("a URL"));
        assert!(check("https://image.tmdb.org/t/p/original/a.jpg").is_ok());
        assert!(check("http://93.184.216.34/a.jpg").is_ok());
        assert!(check("http://127.0.0.1:5432/").is_err());
        assert!(check("http://[::1]/").is_err());
        assert!(check("file:///etc/passwd").is_err());
        assert!(check("ftp://example.com/a.jpg").is_err());
    }
}
