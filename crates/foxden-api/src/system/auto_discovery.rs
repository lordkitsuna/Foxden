//! Client auto-discovery on UDP port 7359, as Jellyfin's
//! `AutoDiscoveryHost`: while the network setting `AutoDiscovery` is on
//! at startup, a datagram containing "who is JellyfinServer?" (any case)
//! is answered with the server's address for that client, its id and
//! name (`ServerDiscoveryInfo` as JSON).
//!
//! Unlike Jellyfin, only clients on the LAN are answered (the
//! `LocalNetworkSubnets`, else loopback and the private ranges; IPv4
//! link-local too): a datagram's source is easily forged, and answering
//! any would make the server a reflector for floods (audit, 2026-12-25).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::time::Duration;
use std::time::Instant;

use foxden_core::LocalNetwork;
use serde::Serialize;
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

use crate::AddressSelector;
use crate::AppState;
use crate::NetworkInterface;
use crate::system::system_routes;

/// Jellyfin's discovery port.
pub const DISCOVERY_PORT: u16 = 7359;

/// The question, lower-cased.
const QUESTION: &str = "who is jellyfinserver?";

/// How long a listing of the host's interfaces answers datagrams.
const INTERFACES_LIFETIME: Duration = Duration::from_secs(30);

/// `ServerDiscoveryInfo` as Jellyfin's `JsonSerializer` writes it: its
/// declaration order, `EndpointAddress` null.
#[derive(Debug, Serialize)]
struct DiscoveryAnswer<'a> {
    #[serde(rename = "Address")]
    address: &'a str,
    #[serde(rename = "Id")]
    id: &'a str,
    #[serde(rename = "Name")]
    name: &'a str,
    #[serde(rename = "EndpointAddress")]
    endpoint_address: Option<&'a str>,
}

/// The host's interfaces, listed again once [`INTERFACES_LIFETIME`] has
/// passed or the enabled address families changed.
#[derive(Debug, Default)]
struct InterfaceCache {
    listed: Option<ListedInterfaces>,
}

/// One listing of the host's interfaces.
#[derive(Debug)]
struct ListedInterfaces {
    at: Instant,
    ipv4: bool,
    ipv6: bool,
    interfaces: Vec<NetworkInterface>,
}

impl InterfaceCache {
    /// The interfaces of the enabled families.
    fn interfaces(&mut self, ipv4: bool, ipv6: bool) -> Vec<NetworkInterface> {
        if let Some(listed) = &self.listed
            && listed.ipv4 == ipv4
            && listed.ipv6 == ipv6
            && listed.at.elapsed() < INTERFACES_LIFETIME
        {
            return listed.interfaces.clone();
        }
        let interfaces = NetworkInterface::host_interfaces(ipv4, ipv6);
        self.listed = Some(ListedInterfaces {
            at: Instant::now(),
            ipv4,
            ipv6,
            interfaces: interfaces.clone(),
        });
        interfaces
    }
}

/// Listens on `0.0.0.0:7359` until `shutdown` when the setting is on; a
/// port that cannot be bound is logged and discovery stays off.
pub async fn run_auto_discovery(state: AppState, shutdown: CancellationToken) {
    if !state.config.network().auto_discovery {
        return;
    }
    let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).await {
        Ok(socket) => socket,
        Err(error) => {
            tracing::error!(%error, port = DISCOVERY_PORT, "Unable to bind to 0.0.0.0:{DISCOVERY_PORT}");
            return;
        }
    };
    serve_discovery(&state, &socket, &shutdown).await;
}

/// Answers the discovery questions arriving on `socket` until `shutdown`.
pub async fn serve_discovery(state: &AppState, socket: &UdpSocket, shutdown: &CancellationToken) {
    let mut buffer = vec![0_u8; 2048];
    let mut interfaces = InterfaceCache::default();
    loop {
        let received = tokio::select! {
            received = socket.recv_from(&mut buffer) => received,
            () = shutdown.cancelled() => return,
        };
        let (length, client) = match received {
            Ok(received) => received,
            Err(error) => {
                tracing::error!(%error, "Failed to receive data from socket");
                continue;
            }
        };
        if !answers(&state.config.local_network(), client.ip()) {
            tracing::debug!(%client, "ignored a discovery datagram from outside the LAN");
            continue;
        }
        let text = String::from_utf8_lossy(&buffer[..length]).to_lowercase();
        if !text.contains(QUESTION) {
            continue;
        }
        let Some(answer) = answer(state, &mut interfaces, client.ip()) else {
            tracing::warn!(
                "Unable to respond to server discovery request because the local ip address could not be determined"
            );
            continue;
        };
        tracing::debug!(%client, "Sending AutoDiscovery response");
        if let Err(error) = socket.send_to(&answer, client).await {
            tracing::error!(%error, "Error sending response message");
        }
    }
}

/// Whether a datagram from `client` is answered: from the LAN `local`,
/// or an IPv4 link-local address (never routed, so never forged from
/// afar).
fn answers(local: &LocalNetwork, client: IpAddr) -> bool {
    let client = client.to_canonical();
    let link_local = match client {
        IpAddr::V4(address) => address.is_link_local(),
        IpAddr::V6(_) => false,
    };
    link_local || local.contains(client)
}

/// The JSON answer for a client at `client`; none without an address.
fn answer(state: &AppState, interfaces: &mut InterfaceCache, client: IpAddr) -> Option<Vec<u8>> {
    let network = state.config.network();
    let interfaces = interfaces.interfaces(network.enable_i_pv4, network.enable_i_pv6);
    let selector = AddressSelector::new(
        &network,
        interfaces,
        state.environment.published_server_url.as_deref(),
    )
    .with_listen_port(state.environment.listen_port);
    let address = selector.smart_api_url_for(client);
    if address.is_empty() {
        return None;
    }
    let name = system_routes::server_name(state);
    let answer = DiscoveryAnswer {
        address: &address,
        id: &state.identity.id,
        name: &name,
        endpoint_address: None,
    };
    Some(serde_json::to_vec(&answer).expect("the answer serializes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    #[test]
    fn only_the_lan_is_answered() {
        let default = LocalNetwork::from_settings(&[], true, true);
        for lan in [
            "127.0.0.1",
            "192.168.1.20",
            "10.1.2.3",
            "172.16.0.9",
            "169.254.10.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(answers(&default, ip(lan)), "{lan}");
        }
        for public in ["203.0.113.9", "8.8.8.8", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!answers(&default, ip(public)), "{public}");
        }
        let configured = LocalNetwork::from_settings(&["203.0.113.0/24".to_owned()], true, true);
        assert!(
            answers(&configured, ip("203.0.113.9")),
            "a configured subnet"
        );
        assert!(
            !answers(&configured, ip("192.168.1.20")),
            "only the configured ones"
        );
        assert!(answers(&configured, ip("127.0.0.1")), "loopback always");
    }

    #[test]
    fn interface_listings_are_reused() {
        let mut cache = InterfaceCache::default();
        let first = cache.interfaces(true, false);
        let at = cache.listed.as_ref().map(|listed| listed.at);
        assert_eq!(cache.interfaces(true, false), first);
        assert_eq!(
            cache.listed.as_ref().map(|listed| listed.at),
            at,
            "not listed again"
        );
        drop(cache.interfaces(true, true));
        assert!(
            cache.listed.as_ref().is_some_and(|listed| listed.ipv6),
            "listed again for other families"
        );
    }
}
