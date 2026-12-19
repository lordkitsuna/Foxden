//! `remote_access`: Jellyfin's `IPBasedAccessValidationMiddleware`. A
//! request from outside the local network gets a bare 503 when remote
//! access is off, or when the remote address filter (an allow-list, or a
//! block-list) turns it away. Every path, the socket included.

use std::net::IpAddr;

use axum::extract::Request;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;
use foxden_core::IpNetwork;
use foxden_model::generated::objects::NetworkConfiguration;

use crate::AppState;
use crate::ClientOrigin;

/// The middleware (inside the client origin, which it reads).
pub async fn remote_access(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let origin = request
        .extensions()
        .get::<ClientOrigin>()
        .cloned()
        .unwrap_or_else(ClientOrigin::unknown);
    let allowed = origin.is_local_connection
        || state.is_in_local_network(origin.remote_ip)
        || allows_remote(&state.config.network(), origin.remote_ip);
    if allowed {
        return next.run(request).await;
    }
    let path: String = form_urlencoded::byte_serialize(request.uri().path().as_bytes()).collect();
    tracing::warn!(
        %path,
        remote_ip = %origin.remote_ip,
        "Blocking request: remote access is off or the address is filtered"
    );
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

/// `NetworkManager.ShouldAllowServerAccess` for an address outside the
/// local network.
fn allows_remote(network: &NetworkConfiguration, address: IpAddr) -> bool {
    if !network.enable_remote_access {
        return false;
    }
    let filter = remote_filter(&network.remote_ip_filter);
    if filter.is_empty() {
        return true;
    }
    let matches = filter.iter().any(|subnet| subnet.contains(address));
    matches != network.is_remote_ip_filter_blacklist
}

/// `InitializeRemote`: the filter's subnets and single addresses (none
/// when its first entry is blank; negated entries are skipped).
fn remote_filter(entries: &[String]) -> Vec<IpNetwork> {
    if entries.first().is_none_or(|first| first.trim().is_empty()) {
        return Vec::new();
    }
    entries
        .iter()
        .filter_map(|entry| IpNetwork::parse_subnet(entry))
        .filter(|(_, negated)| !negated)
        .map(|(subnet, _)| subnet)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::config_defaults;

    fn address(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    #[test]
    fn remote_access_follows_the_settings() {
        let mut network = config_defaults::network_configuration();
        let outside = address("203.0.113.9");
        assert!(allows_remote(&network, outside), "on, no filter");
        network.remote_ip_filter = vec!["203.0.113.0/24".to_owned()];
        assert!(allows_remote(&network, outside), "allow-listed");
        assert!(
            !allows_remote(&network, address("198.51.100.1")),
            "not on the allow-list"
        );
        network.is_remote_ip_filter_blacklist = true;
        assert!(!allows_remote(&network, outside), "block-listed");
        assert!(
            allows_remote(&network, address("198.51.100.1")),
            "not on the block-list"
        );
        network.remote_ip_filter = vec!["198.51.100.1".to_owned()];
        assert!(
            !allows_remote(&network, address("198.51.100.1")),
            "a single address"
        );
        network.enable_remote_access = false;
        network.remote_ip_filter = Vec::new();
        assert!(!allows_remote(&network, outside), "remote access off");
    }
}
