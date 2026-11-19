//! The middleware that gives every request a `ClientOrigin` (Jellyfin's
//! `UseForwardedHeaders` with `ConfigureForwardHeaders`, plus ADR 0006: a
//! Unix socket connection always trusts its proxy's last hop).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::SocketAddr;

use axum::extract::ConnectInfo;
use axum::extract::Request;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Uri;
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use jf_api::ClientOrigin;

use crate::Forwarded;
use crate::IpFamilies;
use crate::KnownProxies;
use crate::UnixSocketPeer;
use crate::shell_state::ShellState;

/// How the request reached us.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Tcp(Option<SocketAddr>),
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
        let peer = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| *address);
        Transport::Tcp(peer)
    };
    let network = shell.app.config.network();
    let families = IpFamilies {
        ipv4: network.enable_i_pv4,
        ipv6: network.enable_i_pv6,
    };
    let proxies = shell.proxies.get(&network.known_proxies, families).await;
    let origin = client_origin(request.headers(), request.uri(), transport, &proxies);
    request.extensions_mut().insert(origin);
    next.run(request).await
}

/// The origin of a request: forwarded headers apply only with known
/// proxies (Jellyfin: `ForwardedHeaders.None` otherwise, then no forward
/// limit), or on a Unix socket (ADR 0006: the last hop only).
#[must_use]
pub fn client_origin(
    headers: &HeaderMap,
    uri: &Uri,
    transport: Transport,
    proxies: &KnownProxies,
) -> ClientOrigin {
    let peer = match transport {
        Transport::Tcp(peer) => peer,
        Transport::UnixSocket => None,
    };
    let forwarded = if !proxies.is_empty() {
        Forwarded::from_headers(headers, peer, proxies, None)
    } else if transport == Transport::UnixSocket {
        Forwarded::from_headers(headers, None, proxies, Some(1))
    } else {
        Forwarded::default()
    };
    let remote_ip = forwarded
        .remote
        .or(peer)
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |address| {
            address.ip().to_canonical()
        });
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
        let peer = Some("[::ffff:192.168.1.20]:5000".parse().unwrap());
        let origin = client_origin(
            &forwarded_headers(),
            &Uri::from_static("/"),
            Transport::Tcp(peer),
            &KnownProxies::default(),
        );
        assert_eq!(origin.remote_ip, ip("192.168.1.20"));
        assert_eq!(origin.scheme, "http");
        assert_eq!(origin.host.as_deref(), Some("server:8096"));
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
            }
        );
    }
}
