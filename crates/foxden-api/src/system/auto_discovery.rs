//! Client auto-discovery on UDP port 7359, as Jellyfin's
//! `AutoDiscoveryHost`: while the network setting `AutoDiscovery` is on
//! at startup, a datagram containing "who is JellyfinServer?" (any case)
//! is answered with the server's address for that client, its id and
//! name (`ServerDiscoveryInfo` as JSON).

use std::net::IpAddr;
use std::net::Ipv4Addr;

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
        let text = String::from_utf8_lossy(&buffer[..length]).to_lowercase();
        if !text.contains(QUESTION) {
            continue;
        }
        let Some(answer) = answer(state, client.ip()) else {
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

/// The JSON answer for a client at `client`; none without an address.
fn answer(state: &AppState, client: IpAddr) -> Option<Vec<u8>> {
    let network = state.config.network();
    let interfaces = NetworkInterface::host_interfaces(network.enable_i_pv4, network.enable_i_pv6);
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
