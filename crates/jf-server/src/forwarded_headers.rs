//! `Forwarded`: what `X-Forwarded-For/Proto/Host` change about a request,
//! following ASP.NET Core 9's `ForwardedHeadersMiddleware.ApplyForwarders`
//! with Jellyfin's options (no header symmetry, no prefix header).

use std::net::IpAddr;
use std::net::SocketAddr;

use axum::http::HeaderMap;

use crate::KnownProxies;

const FORWARDED_FOR: &str = "x-forwarded-for";
const FORWARDED_PROTO: &str = "x-forwarded-proto";
const FORWARDED_HOST: &str = "x-forwarded-host";

/// The request values replaced by forwarded headers; `None` = unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forwarded {
    pub remote: Option<SocketAddr>,
    pub scheme: Option<String>,
    pub host: Option<String>,
}

/// One hop's values, right to left.
#[derive(Default)]
struct Hop<'a> {
    remote: Option<&'a str>,
    scheme: Option<&'a str>,
    host: Option<&'a str>,
}

impl Forwarded {
    /// Walks the hops from the right while each sender is trusted: the
    /// connection's peer first (`None`, a Unix socket, is trusted as ASP.NET
    /// trusts a missing address), then each forwarded address. With no known
    /// proxies every hop up to `limit` is trusted.
    #[must_use]
    pub fn from_headers(
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        proxies: &KnownProxies,
        limit: Option<usize>,
    ) -> Self {
        let hops = hops(headers, limit);
        let check_known = !proxies.is_empty();
        let mut current = peer;
        let mut changed = false;
        let mut forwarded = Self::default();
        for hop in hops {
            if let Some(sender) = current
                && check_known
                && !proxies.contains(sender.ip())
            {
                break;
            }
            match hop.remote.map(parse_endpoint) {
                Some(Some(endpoint)) => {
                    changed = true;
                    current = Some(endpoint);
                }
                Some(None) => break,
                None => {}
            }
            if let Some(scheme) = hop.scheme.filter(|scheme| valid_scheme(scheme)) {
                changed = true;
                forwarded.scheme = Some(scheme.to_owned());
            }
            if let Some(host) = hop.host.filter(|host| valid_host(host)) {
                changed = true;
                forwarded.host = Some(host.to_owned());
            }
        }
        if !changed {
            return Self::default();
        }
        forwarded.remote = current;
        forwarded
    }
}

/// The hops, rightmost first, at most `limit`.
fn hops(headers: &HeaderMap, limit: Option<usize>) -> Vec<Hop<'_>> {
    let remotes = comma_separated_values(headers, FORWARDED_FOR);
    let schemes = comma_separated_values(headers, FORWARDED_PROTO);
    let hosts = comma_separated_values(headers, FORWARDED_HOST);
    let mut count = remotes.len().max(schemes.len()).max(hosts.len());
    if let Some(limit) = limit {
        count = count.min(limit);
    }
    (0..count)
        .map(|index| Hop {
            remote: from_right(&remotes, index),
            scheme: from_right(&schemes, index),
            host: from_right(&hosts, index),
        })
        .collect()
}

/// The `index`th value counting from the right.
fn from_right<'a>(values: &[&'a str], index: usize) -> Option<&'a str> {
    values
        .len()
        .checked_sub(index + 1)
        .map(|position| values[position])
}

/// `StringValues.GetCommaSeparatedValues`: all lines of the header split on
/// commas outside quotes, trimmed, quotes removed, empty entries dropped.
fn comma_separated_values<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    let mut values = Vec::new();
    for line in headers.get_all(name) {
        let Ok(line) = line.to_str() else { continue };
        let mut start = 0;
        let mut quoted = false;
        for (index, character) in line.char_indices().chain([(line.len(), ',')]) {
            match character {
                '"' => quoted = !quoted,
                ',' if !quoted => {
                    let value = line[start..index].trim();
                    let value = value
                        .strip_prefix('"')
                        .and_then(|inner| inner.strip_suffix('"'))
                        .unwrap_or(value);
                    if !value.is_empty() {
                        values.push(value);
                    }
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    values
}

/// `IPEndPoint.TryParse`: an address with an optional `:port` (IPv6 in
/// brackets when a port follows); port 0 when absent.
fn parse_endpoint(text: &str) -> Option<SocketAddr> {
    let mut address_end = text.len();
    if let Some(colon) = text.rfind(':')
        && colon > 0
        && (text.as_bytes()[colon - 1] == b']' || !text[..colon].contains(':'))
    {
        address_end = colon;
    }
    let address_text = &text[..address_end];
    let address_text = address_text
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(address_text);
    let address: IpAddr = address_text.parse().ok()?;
    let port = if address_end == text.len() {
        0
    } else {
        let digits = &text[address_end + 1..];
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u16>().ok()?
    };
    Some(SocketAddr::new(address, port))
}

fn valid_scheme(scheme: &str) -> bool {
    scheme
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// ASP.NET `TryValidateHost`: a reg-name or `[IPv6]`, then an optional
/// `:digits`.
fn valid_host(host: &str) -> bool {
    let host_char = |byte: u8| byte.is_ascii_alphanumeric() || b"!$&'()-._~".contains(&byte);
    let port_ok = |rest: &str| {
        rest.strip_prefix(':').is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    if let Some(inner) = host.strip_prefix('[') {
        let end = inner
            .bytes()
            .position(|byte| !(byte.is_ascii_hexdigit() || byte == b':' || byte == b'.'));
        return match end {
            Some(end) if inner.as_bytes()[end] == b']' && end >= 3 => {
                let rest = &inner[end + 1..];
                rest.is_empty() || port_ok(rest)
            }
            _ => false,
        };
    }
    if host.starts_with(':') {
        return false;
    }
    match host.bytes().position(|byte| !host_char(byte)) {
        None => true,
        Some(index) => port_ok(&host[index..]),
    }
}

#[cfg(test)]
mod tests;
