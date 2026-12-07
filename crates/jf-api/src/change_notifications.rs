//! `run_change_notifications`: the tasks sending `UserDataChanged` and
//! `LibraryChanged` as their batches come due (Jellyfin's hosted
//! notifier services).

use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::library_change_notifier::LibraryChangeNotifier;
use crate::user_data_notifier::UserDataNotifier;

/// Sends change notifications until `shutdown`.
pub async fn run_change_notifications(state: AppState, shutdown: CancellationToken) {
    tokio::join!(
        UserDataNotifier::run(state.clone(), shutdown.clone()),
        LibraryChangeNotifier::run(state, shutdown),
    );
}
