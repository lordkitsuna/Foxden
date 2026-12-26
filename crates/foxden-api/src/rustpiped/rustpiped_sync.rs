//! Syncing linked users' rustpiped subscriptions into their libraries
//! (ADR 0010, P20.9c), one at a time: the sync itself is
//! `foxden_providers::SubscriptionSync`; here are the settings, the turn,
//! telling clients, the history and the record of the sync. Pictures are
//! kept in `<metadata>/rustpiped`, as rustpiped's addresses do not last.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use chrono::Utc;
use foxden_library::build::BuildContext;
use foxden_providers::FeedCursor;
use foxden_providers::LiveChannel;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use foxden_providers::RustpipedKey;
use foxden_providers::SubscriptionSync;
use foxden_providers::SubscriptionSyncError;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;
use crate::ConfigError;
use crate::items::collection_routes;
use crate::rustpiped::rustpiped_history;
use crate::rustpiped::rustpiped_routes;

/// Why a sync failed.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// rustpiped refused or could not be reached.
    #[error(transparent)]
    Rustpiped(#[from] RustpipedError),
    /// The database failed.
    #[error("database: {0}")]
    Database(#[from] foxden_db::Error),
    /// `rustpiped.toml` cannot be read.
    #[error("rustpiped settings: {0}")]
    Settings(#[from] ConfigError),
}

impl From<SubscriptionSyncError> for SyncError {
    fn from(error: SubscriptionSyncError) -> Self {
        match error {
            SubscriptionSyncError::Rustpiped(error) => Self::Rustpiped(error),
            SubscriptionSyncError::Database(error) => Self::Database(error),
        }
    }
}

/// How a run over every linked user ended.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncRun {
    /// Users whose sync failed (logged), keys rustpiped refuses aside.
    pub failed: usize,
    /// Users whose key rustpiped refuses: theirs to replace.
    pub refused: usize,
}

/// What a run over the linked users does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    /// Syncs each user.
    Full,
    /// Syncs the users whose live broadcasts changed since their last
    /// sync (one `/x/live` request each otherwise).
    LiveChanges,
}

/// The live broadcasts of the users synced, as last seen.
pub type LiveSeen = Mutex<HashMap<Uuid, BTreeSet<String>>>;

/// The users whose sync after linking is queued or running: linking
/// again meanwhile starts no other (each waits for the one sync turn).
#[derive(Debug, Default)]
pub struct LinkSyncs {
    users: Mutex<HashSet<Uuid>>,
}

/// A user's sync after linking, queued or running; the user is let go
/// on drop.
pub struct LinkSync {
    syncs: Arc<LinkSyncs>,
    user_id: Uuid,
}

impl LinkSyncs {
    /// The sync of `user_id` to run, or `None` when one is queued or
    /// running already.
    #[must_use = "the user stays queued only while the LinkSync is held"]
    pub fn begin(syncs: &Arc<Self>, user_id: Uuid) -> Option<LinkSync> {
        let mut users = syncs.users.lock().unwrap_or_else(PoisonError::into_inner);
        users.insert(user_id).then(|| LinkSync {
            syncs: Arc::clone(syncs),
            user_id,
        })
    }
}

impl Drop for LinkSync {
    fn drop(&mut self) {
        self.syncs
            .users
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.user_id);
    }
}

/// Syncs every linked user (or only those `kind` asks for), until
/// `cancel`; per-user failures are logged and counted. `progress` hears
/// the share done, 0 to 100.
///
/// # Errors
/// The settings or the links cannot be read.
pub async fn sync_all(
    state: &AppState,
    kind: SyncKind,
    cancel: &CancellationToken,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<SyncRun, SyncError> {
    let Some(address) = address(state)? else {
        return Ok(SyncRun::default());
    };
    let users: Vec<Uuid> = state
        .database
        .rustpiped_accounts()
        .all()
        .await?
        .into_iter()
        .map(|account| account.user_id)
        .collect();
    let mut run = SyncRun::default();
    for (done, user_id) in users.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        let synced = match kind {
            SyncKind::Full => sync_account(state, &address, *user_id).await,
            SyncKind::LiveChanges => sync_if_live_changed(state, &address, *user_id).await,
        };
        match synced {
            Ok(()) => {}
            Err(SyncError::Rustpiped(RustpipedError::Unauthorized)) => {
                run.refused += 1;
                tracing::warn!(user = %user_id, "rustpiped refuses the user's API key");
            }
            Err(error) => {
                run.failed += 1;
                tracing::warn!(user = %user_id, %error, "rustpiped sync failed");
            }
        }
        #[expect(clippy::cast_precision_loss, reason = "a share of a user count")]
        progress((done + 1) as f64 * 100.0 / users.len() as f64);
    }
    Ok(run)
}

/// Syncs one user, when linked.
///
/// # Errors
/// rustpiped or the database fails.
pub async fn sync_user(state: &AppState, user_id: Uuid) -> Result<(), SyncError> {
    match address(state)? {
        Some(address) => sync_account(state, &address, user_id).await,
        None => Ok(()),
    }
}

/// Syncs the user when the broadcasts live now differ from those of
/// their last sync.
async fn sync_if_live_changed(
    state: &AppState,
    address: &str,
    user_id: Uuid,
) -> Result<(), SyncError> {
    let Some(account) = state.database.rustpiped_accounts().get(user_id).await? else {
        return Ok(());
    };
    let key = RustpipedKey::new(account.api_key);
    let client = RustpipedClient::try_new(&state.rustpiped.http, address, &key)?;
    let live = live_ids(&client.live().await?);
    let seen = state
        .rustpiped
        .live_seen
        .lock()
        .expect("the live list is not poisoned")
        .get(&user_id)
        .cloned();
    if seen.as_ref() == Some(&live) {
        return Ok(());
    }
    sync_account(state, address, user_id).await
}

/// What tells live broadcasts apart: channel and start.
fn live_ids(live: &[LiveChannel]) -> BTreeSet<String> {
    live.iter()
        .map(|channel| {
            let started = channel.started.map(|started| started.timestamp_millis());
            format!("{:?}:{}:{started:?}", channel.service, channel.id)
        })
        .collect()
}

fn address(state: &AppState) -> Result<Option<String>, SyncError> {
    let address = rustpiped_routes::load_settings(state)?.address;
    Ok(Some(address).filter(|address| !address.is_empty()))
}

/// Syncs the user's link as it stands once it is this sync's turn.
async fn sync_account(state: &AppState, address: &str, user_id: Uuid) -> Result<(), SyncError> {
    let _turn = state.rustpiped.sync_turn.lock().await;
    let Some(account) = state.database.rustpiped_accounts().get(user_id).await? else {
        return Ok(());
    };
    let Some(library_id) = account.library_id else {
        return Ok(());
    };
    let Some(library) = state.database.libraries().get(library_id).await? else {
        return Ok(());
    };
    let key = RustpipedKey::new(account.api_key.clone());
    let client = RustpipedClient::try_new(&state.rustpiped.http, address, &key)?;
    let sort = collection_routes::sort_settings(state);
    let context = BuildContext {
        data_dir: &state.environment.paths.data_dir,
        path_case: state.config.item_path_case(),
        sort: &sort,
        library: &library,
        now: Utc::now(),
        content_types: &[],
        metadata_language: "",
    };
    let pictures = state.environment.paths.metadata_dir().join("rustpiped");
    let synced = SubscriptionSync {
        database: &state.database,
        client: &client,
        account: &account,
        context: &context,
        country: &state.config.server().metadata_country_code,
        pictures: &pictures,
        images: &state.remote_images,
    }
    .run()
    .await?;
    let Some(synced) = synced else {
        return Ok(());
    };
    if !synced.changes.is_empty() {
        // Only the owner's clients hear of it (filtered per user); no
        // server events, which plugins and webhooks would receive.
        state
            .feeds
            .library_changes
            .record(&state.config, &synced.changes);
    }
    // Positions from rustpiped's history (P20.9g): a failure leaves them
    // for the next sync.
    let history =
        rustpiped_history::pull(state, &client, user_id, account.history_pulled_at, None).await;
    let history_pulled_at = history.unwrap_or_else(|error| {
        tracing::warn!(user = %user_id, %error, "the rustpiped history cannot be read");
        None
    });
    state
        .database
        .rustpiped_accounts()
        .record_sync(
            &account,
            synced.cursor.as_ref().map(FeedCursor::as_str),
            context.now,
            history_pulled_at,
        )
        .await?;
    state
        .rustpiped
        .live_seen
        .lock()
        .expect("the live list is not poisoned")
        .insert(user_id, live_ids(&synced.live));
    tracing::info!(
        user = %user_id,
        channels = synced.channels,
        feed_items = synced.feed_items,
        added = synced.changes.added.len(),
        updated = synced.changes.updated.len(),
        removed = synced.changes.removed.len(),
        "rustpiped subscriptions synced"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_sync_after_linking_at_a_time() {
        let syncs = Arc::new(LinkSyncs::default());
        let user = Uuid::from_u128(1);
        let first = LinkSyncs::begin(&syncs, user).expect("the first sync");
        assert!(
            LinkSyncs::begin(&syncs, user).is_none(),
            "linking again meanwhile queues no other"
        );
        assert!(
            LinkSyncs::begin(&syncs, Uuid::from_u128(2)).is_some(),
            "another user's is their own"
        );
        drop(first);
        assert!(
            LinkSyncs::begin(&syncs, user).is_some(),
            "once it ended, a new link syncs again"
        );
    }
}
