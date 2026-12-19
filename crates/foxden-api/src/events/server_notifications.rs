//! `run_server_notifications`: the tasks sending the server's own
//! WebSocket messages (Jellyfin's hosted notifier services and
//! `SessionManager.OnApplicationStopping`): `UserDataChanged`,
//! `LibraryChanged` and `RefreshProgress` as they come due, and
//! `ServerRestarting` or `ServerShuttingDown` to every session when the
//! server stops, after which every socket is closed.

use foxden_model::generated::enums::SessionMessageType;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::events::library_change_notifier::LibraryChangeNotifier;
use crate::events::refresh_progress_notifier::RefreshProgressNotifier;
use crate::events::user_data_notifier::UserDataNotifier;
use crate::sessions::web_socket_connection;

/// Sends the notifications until `shutdown`; the stop notice when the
/// server's own shutdown token is cancelled.
pub async fn run_server_notifications(state: AppState, shutdown: CancellationToken) {
    tokio::join!(
        UserDataNotifier::run(state.clone(), shutdown.clone()),
        LibraryChangeNotifier::run(state.clone(), shutdown.clone()),
        RefreshProgressNotifier::run(state.clone(), shutdown),
        announce_stop(state),
    );
}

/// `OnApplicationStopping`: tells every session the server restarts or
/// shuts down (data `""`), then closes the sockets.
async fn announce_stop(state: AppState) {
    state.environment.shutdown.cancelled().await;
    let message_type = if state.environment.restart_requested() {
        SessionMessageType::ServerRestarting
    } else {
        SessionMessageType::ServerShuttingDown
    };
    let message = json!({
        "Data": "",
        "MessageId": web_socket_connection::new_message_id(),
        "MessageType": message_type,
    });
    tracing::info!("Sending shutdown notifications");
    let text = message.to_string();
    for session_id in state.sessions.session_ids() {
        state.session_sockets.send(&session_id, text.clone());
    }
    state.session_sockets.close_all();
}
