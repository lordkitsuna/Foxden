//! `ClientOrigin`: who sent a request, after forwarded headers.

use std::convert::Infallible;
use std::net::IpAddr;
use std::net::Ipv4Addr;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

/// The client's address, scheme and host as Jellyfin sees them after
/// `UseForwardedHeaders` (set by the server's HTTP shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientOrigin {
    /// Jellyfin `GetNormalizedRemoteIP`: IPv4-mapped addresses as IPv4,
    /// loopback when the address is unknown.
    pub remote_ip: IpAddr,
    /// `http` unless a trusted proxy said otherwise.
    pub scheme: String,
    /// The `Host` (or HTTP/2 authority), or a trusted `X-Forwarded-Host`.
    pub host: Option<String>,
    /// Jellyfin `HttpContext.IsLocal`: the connection's local and remote
    /// addresses (remote after forwarding) are equal, or both unknown.
    pub is_local_connection: bool,
}

impl ClientOrigin {
    /// A request whose origin is unknown (Jellyfin: loopback over HTTP).
    #[must_use]
    pub fn unknown() -> Self {
        Self {
            remote_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            scheme: "http".to_owned(),
            host: None,
            is_local_connection: true,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientOrigin {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<Self>()
            .cloned()
            .unwrap_or_else(Self::unknown))
    }
}
