//! `UserDataNotifier`: Jellyfin's `UserDataChangeNotifier`. Saving a
//! user's data for an item (other than playback progress) queues the item
//! and its owner or parent; 500 ms after the last save the user's
//! sessions get `UserDataChanged` with the user data of each item queued.

use std::collections::HashMap;
use std::collections::HashSet;
use std::time::Duration;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::ItemLists;
use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::UserDataChangeInfo;
use foxden_model::generated::objects::UserDataChangedMessage;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::UserDataBatch;
use crate::sessions::session_events;
use crate::sessions::web_socket_connection;
use crate::state::change_batcher::ChangeBatcher;
use crate::users::user_checks;

/// `UpdateDuration`.
const UPDATE_DURATION: Duration = Duration::from_millis(500);

/// The items whose user data changed, by user.
#[derive(Debug, Default)]
pub struct UserDataNotifier {
    batcher: ChangeBatcher<HashMap<Uuid, Vec<ItemId>>>,
}

impl UserDataNotifier {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The user's data for `items` was saved (`UserDataSaved`; leave out
    /// playback progress): each item and its owner or parent, for their
    /// played indicators.
    pub fn saved(&self, user_id: Uuid, items: &[Item]) {
        self.batcher.add(UPDATE_DURATION, |batch| {
            let queued = batch.entry(user_id).or_default();
            for item in items {
                queued.push(item.id);
                if let Some(parent) = item.links.owner_id.or(item.links.parent_id) {
                    queued.push(parent);
                }
            }
        });
    }

    /// Sends the batches as they come due, until `shutdown`.
    pub async fn run(state: AppState, shutdown: CancellationToken) {
        loop {
            let batch = tokio::select! {
                batch = state.feeds.user_data.batcher.next() => batch,
                () = shutdown.cancelled() => return,
            };
            for (user_id, items) in batch {
                if let Err(error) = send(&state, user_id, items).await {
                    tracing::warn!(?error, %user_id, "cannot send UserDataChanged");
                }
            }
        }
    }
}

/// Sends the user's data for `queued` to the user's sessions.
async fn send(state: &AppState, user_id: Uuid, queued: Vec<ItemId>) -> Result<(), ApiError> {
    if state.sessions.session_ids_of_user(user_id).is_empty() {
        return Ok(());
    }
    let Some(user) = user_checks::find_user(state, user_id).await? else {
        return Ok(());
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for id in queued {
        if seen.insert(id) {
            ids.push(id);
        }
    }
    // Only the columns user data DTOs read: no lists (`ItemLists::BASIC`),
    // in the order given.
    let items = state
        .database
        .items()
        .get_many_with(&ids, ItemLists::BASIC)
        .await?;
    let batch = UserDataBatch::load(state, &user, &items, &DtoOptions::default()).await?;
    let mut list = Vec::with_capacity(items.len());
    for item in &items {
        list.push(batch.user_data(item, false).0);
    }
    let message = UserDataChangedMessage {
        data: Some(UserDataChangeInfo {
            user_data_list: list,
            user_id: JfGuid::from(user_id),
        }),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::UserDataChanged,
    };
    let text =
        serde_json::to_string(&message).map_err(|error| ApiError::Internal(error.to_string()))?;
    session_events::send_to_user(state, user_id, &text);
    Ok(())
}
