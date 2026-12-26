//! The middleware that gives every request a `ClientOrigin` (Jellyfin's
//! `UseForwardedHeaders` with `ConfigureForwardHeaders`, plus ADR 0006: a
//! Unix socket connection always trusts its proxy's last hop).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use axum::extract::ConnectInfo;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Uri;
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use foxden_api::ClientOrigin;
use foxden_web::ClientHost;
use foxden_web::HttpsRequest;

use crate::Forwarded;
use crate::IpFamilies;
use crate::KnownProxies;
use crate::TcpConnection;
use crate::UnixSocketPeer;
use crate::shell_state::ShellState;

/// How the request reached us.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The connection's ends, when known (tests may have none).
    Tcp(Option<TcpConnection>),
    UnixSocket,
}

pub async fn resolve_client_origin(
    State(shell): State<ShellState>,
    mut request: Request,
    next: Next,
) -> Response {
    let transport = if request.extensions().get::<UnixSocketPeer>().is_some() {
        Transport::UnixSocket
    } else {
        let connection = request
            .extensions()
            .get::<ConnectInfo<TcpConnection>>()
            .map(|ConnectInfo(connection)| *connection);
        Transport::Tcp(connection)
    };
    let network = shell.app.config.network();
    let families = IpFamilies {
        ipv4: network.enable_i_pv4,
        ipv6: network.enable_i_pv6,
    };
    let proxies = shell.proxies.get(&network.known_proxies, families).await;
    let origin = client_origin(request.headers(), request.uri(), transport, &proxies);
    if origin.scheme == "https" || says_https(request.headers()) {
        // The web client's cookies are then `Secure`.
        request.extensions_mut().insert(HttpsRequest);
    }
    if let Some(host) = &origin.host {
        request.extensions_mut().insert(ClientHost(host.clone()));
    }
    request.extensions_mut().insert(origin);
    next.run(request).await
}

/// Whether the request says the browser's side is HTTPS, whoever sent
/// it: `X-Forwarded-Proto: https` (its first hop) or an `https` origin.
/// Not trusted for anything but the cookies' `Secure` flag, which costs
/// nothing when wrong: a proxy left out of `KnownProxies` still gets
/// secure cookies (audit, 2026-12-25).
fn says_https(headers: &HeaderMap) -> bool {
    let first_word = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .map(|value| value.trim().to_ascii_lowercase())
    };
    first_word("x-forwarded-proto").is_some_and(|proto| proto == "https")
        || first_word("origin").is_some_and(|origin| origin.starts_with("https://"))
}

/// `X-Forwarded-For`, which the warning below looks for.
const FORWARDED_FOR: &str = "x-forwarded-for";

/// Logged once per process: a request carried `X-Forwarded-For` that was
/// not applied, so a proxy in front is probably not in `KnownProxies` and
/// every client it forwards looks like the proxy (often a LAN address).
fn warn_untrusted_forwarding(peer: Option<SocketAddr>) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        let peer = peer.map_or_else(|| "unknown".to_owned(), |peer| peer.ip().to_string());
        tracing::warn!(
            %peer,
            "ignored X-Forwarded-For from an untrusted peer; add your reverse proxy to KnownProxies \
             (network.toml) or clients behind it are treated as the proxy's address"
        );
    }
}

/// The origin of a request. Forwarded headers apply with known proxies
/// (Jellyfin: `ForwardedHeaders.None` otherwise, then no forward limit).
/// With none configured they still apply, last hop only, on the Unix socket
/// and from a loopback TCP peer (ADR 0006: a proxy is required, and on the
/// same host it is the only loopback client; Jellyfin ignores them there,
/// which makes every proxied client look local).
#[must_use]
pub fn client_origin(
    headers: &HeaderMap,
    uri: &Uri,
    transport: Transport,
    proxies: &KnownProxies,
) -> ClientOrigin {
    let (peer, local) = match transport {
        Transport::Tcp(connection) => (
            connection.map(|connection| connection.remote),
            connection.and_then(|connection| connection.local),
        ),
        Transport::UnixSocket => (None, None),
    };
    let peer_is_loopback = peer.is_some_and(|peer| peer.ip().to_canonical().is_loopback());
    let forwarded = if !proxies.is_empty() {
        Forwarded::from_headers(headers, peer, proxies, None)
    } else if transport == Transport::UnixSocket || peer_is_loopback {
        Forwarded::from_headers(headers, peer, proxies, Some(1))
    } else {
        Forwarded::default()
    };
    if forwarded.remote.is_none() && headers.contains_key(FORWARDED_FOR) {
        warn_untrusted_forwarding(peer);
    }
    let remote = forwarded.remote.or(peer).map(|address| address.ip());
    // Jellyfin `HttpContext.IsLocal`: both addresses unknown, or equal.
    let local_ip = local.map(|address| address.ip());
    let is_local_connection = match (local_ip, remote) {
        (None, None) => true,
        (local, remote) => local == remote,
    };
    let remote_ip = remote.map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |ip| ip.to_canonical());
    let host = forwarded.host.or_else(|| {
        headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .map(str::to_owned)
            .or_else(|| uri.authority().map(ToString::to_string))
    });
    ClientOrigin {
        remote_ip,
        scheme: forwarded.scheme.unwrap_or_else(|| "http".to_owned()),
        host,
        is_local_connection,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn forwarded_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("server:8096"));
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 203.0.113.9"),
        );
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn tcp_without_known_proxies_ignores_forwarding() {
        let connection = TcpConnection {
            remote: "[::ffff:192.168.1.20]:5000".parse().unwrap(),
            local: Some("[::ffff:192.168.1.2]:8096".parse().unwrap()),
        };
        let origin = client_origin(
            &forwarded_headers(),
            &Uri::from_static("/"),
            Transport::Tcp(Some(connection)),
            &KnownProxies::default(),
        );
        assert_eq!(origin.remote_ip, ip("192.168.1.20"));
        assert_eq!(origin.scheme, "http");
        assert_eq!(origin.host.as_deref(), Some("server:8096"));
        assert!(!origin.is_local_connection);
    }

    #[test]
    fn a_loopback_proxy_is_trusted_for_the_last_hop() {
        for remote in ["127.0.0.1:5000", "[::1]:5000", "[::ffff:127.0.0.1]:5000"] {
            let connection = TcpConnection {
                remote: remote.parse().unwrap(),
                local: Some("127.0.0.1:8096".parse().unwrap()),
            };
            let origin = client_origin(
                &forwarded_headers(),
                &Uri::from_static("/"),
                Transport::Tcp(Some(connection)),
                &KnownProxies::default(),
            );
            assert_eq!(origin.remote_ip, ip("203.0.113.9"), "from {remote}");
            assert_eq!(origin.scheme, "https");
            assert!(!origin.is_local_connection, "the client is not the proxy");
        }
    }

    #[test]
    fn same_addresses_are_a_local_connection() {
        let connection = TcpConnection {
            remote: "127.0.0.1:5000".parse().unwrap(),
            local: Some("127.0.0.1:8096".parse().unwrap()),
        };
        let origin = client_origin(
            &HeaderMap::new(),
            &Uri::from_static("/"),
            Transport::Tcp(Some(connection)),
            &KnownProxies::default(),
        );
        assert!(origin.is_local_connection);
    }

    #[test]
    fn unix_socket_trusts_the_last_hop() {
        let origin = client_origin(
            &forwarded_headers(),
            &Uri::from_static("/"),
            Transport::UnixSocket,
            &KnownProxies::default(),
        );
        assert_eq!(origin.remote_ip, ip("203.0.113.9"));
        assert_eq!(origin.scheme, "https");
        assert!(
            !origin.is_local_connection,
            "a forwarded client is not local"
        );
    }

    #[test]
    fn https_is_heard_from_any_peer_for_cookies() {
        assert!(says_https(&forwarded_headers()), "X-Forwarded-Proto");
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("HTTPS, http"));
        assert!(says_https(&headers), "the first hop, any case");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://media.example"),
        );
        assert!(says_https(&headers), "an https origin");
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://media.example"),
        );
        assert!(!says_https(&headers), "plain HTTP");
        assert!(!says_https(&HeaderMap::new()), "nothing said");
    }

    #[test]
    fn unknown_origin_is_loopback() {
        let origin = client_origin(
            &HeaderMap::new(),
            &Uri::from_static("http://media.example/x"),
            Transport::UnixSocket,
            &KnownProxies::default(),
        );
        assert_eq!(
            origin,
            ClientOrigin {
                remote_ip: ip("127.0.0.1"),
                scheme: "http".to_owned(),
                host: Some("media.example".to_owned()),
                is_local_connection: true,
            }
        );
    }
}
