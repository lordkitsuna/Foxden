//! `LibraryChangeNotifier`: the library part of Jellyfin's
//! `LibraryChangedNotifier`. Items a scan or an edit adds, changes or
//! removes are queued (folders too; by-name items other than artists and
//! items with neither children nor a path are left out); once
//! `LibraryUpdateDuration` seconds pass without another change, every user
//! with a session gets `LibraryChanged` on their sessions: the ids (`N`
//! format) they may see, removed ones always, and every library of theirs
//! as `CollectionFolders` when a folder gained or lost items.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::LibraryChangedMessage;
use foxden_model::generated::objects::LibraryUpdateInfo;
use tokio_util::sync::CancellationToken;

use crate::ApiError;
use crate::AppState;
use crate::config::config_store::ConfigStore;
use crate::hls::hls_sources::HlsSources;
use crate::items::item_list;
use crate::sessions::session_events;
use crate::sessions::web_socket_connection;
use crate::state::change_batcher::ChangeBatcher;
use crate::users::user_checks;

/// The changes since the last message.
#[derive(Debug, Default)]
struct LibraryBatch {
    added: Vec<ItemId>,
    updated: Vec<ItemId>,
    removed: Vec<ItemId>,
    folders_added_to: Vec<ItemId>,
    folders_removed_from: Vec<ItemId>,
}

/// The queued library changes.
#[derive(Debug)]
pub struct LibraryChangeNotifier {
    batcher: ChangeBatcher<LibraryBatch>,
    /// Emptied at every change, before the batch waits (`HlsSources`).
    hls_sources: Arc<HlsSources>,
}

impl LibraryChangeNotifier {
    #[must_use]
    pub fn new(hls_sources: Arc<HlsSources>) -> Self {
        Self {
            batcher: ChangeBatcher::default(),
            hls_sources,
        }
    }

    /// A scan's changes (`ItemAdded`, `ItemUpdated`, `ItemRemoved`); every
    /// change, reported or not, also empties the HLS sources at once.
    pub fn record(&self, config: &ConfigStore, changes: &LibraryChanges) {
        if !(changes.added.is_empty() && changes.updated.is_empty() && changes.removed.is_empty()) {
            self.hls_sources.clear();
        }
        let reported = |item: &&ChangedItem| is_reported(item);
        self.batcher.add(update_duration(config), |batch| {
            for item in changes.added.iter().filter(reported) {
                batch.added.push(item.id);
                batch.folders_added_to.extend(item.parent_id);
            }
            for item in changes.updated.iter().filter(reported) {
                batch.updated.push(item.id);
            }
            for item in changes.removed.iter().filter(reported) {
                batch.removed.push(item.id);
                batch.folders_removed_from.extend(item.parent_id);
            }
        });
    }

    /// An item changed outside a scan (`ItemUpdated`: an edit, an image).
    pub fn updated(&self, config: &ConfigStore, item: &Item) {
        self.record(
            config,
            &LibraryChanges {
                updated: vec![ChangedItem::from_item(item)],
                ..LibraryChanges::default()
            },
        );
    }

    /// Sends the batches as they come due, until `shutdown`.
    pub async fn run(state: AppState, shutdown: CancellationToken) {
        loop {
            let batch = tokio::select! {
                batch = state.feeds.library_changes.batcher.next() => batch,
                () = shutdown.cancelled() => return,
            };
            if let Err(error) = send(&state, batch).await {
                tracing::warn!(?error, "cannot send LibraryChanged");
            }
        }
    }
}

/// `LibraryUpdateDuration` (seconds).
fn update_duration(config: &ConfigStore) -> Duration {
    let seconds = config.server().library_update_duration;
    Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
}

/// `FilterItem`: folders and items with a path, no by-name items but
/// artists (all our items come from libraries).
fn is_reported(item: &ChangedItem) -> bool {
    let by_name = matches!(
        item.kind,
        ItemKind::Genre
            | ItemKind::MusicGenre
            | ItemKind::Person
            | ItemKind::Studio
            | ItemKind::Year
    );
    (item.is_folder || item.has_path) && !by_name
}

/// The ids once each, in order.
fn distinct(ids: &[ItemId]) -> Vec<ItemId> {
    let mut seen = HashSet::new();
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// The root folders: the physical root and the user root it stands for.
#[derive(Debug, Clone, Copy)]
struct Roots {
    aggregate: Option<ItemId>,
    user_root: Option<ItemId>,
}

/// Sends each user with a session what changed for them.
async fn send(state: &AppState, mut batch: LibraryBatch) -> Result<(), ApiError> {
    let users = state.sessions.primary_user_ids();
    if users.is_empty() {
        return Ok(());
    }
    let added: HashSet<ItemId> = batch.added.iter().copied().collect();
    batch.updated.retain(|id| !added.contains(id));
    let roots = Roots {
        aggregate: item_list::root(state, ItemKind::AggregateFolder)
            .await?
            .map(|root| root.id),
        user_root: item_list::root(state, ItemKind::UserRootFolder)
            .await?
            .map(|root| root.id),
    };
    for user_id in users {
        let Some(user) = user_checks::find_user(state, user_id).await? else {
            continue;
        };
        let info = update_info(state, &user, &batch, roots).await?;
        if is_empty(&info) {
            continue;
        }
        let message = LibraryChangedMessage {
            data: Some(info),
            message_id: web_socket_connection::new_message_id(),
            message_type: SessionMessageType::LibraryChanged,
        };
        let text = serde_json::to_string(&message)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        session_events::send_to_user(state, user_id, &text);
    }
    Ok(())
}

/// `GetLibraryUpdateInfo` for `user`.
async fn update_info(
    state: &AppState,
    user: &UserDetails,
    batch: &LibraryBatch,
    roots: Roots,
) -> Result<LibraryUpdateInfo, ApiError> {
    let mut candidates = Vec::new();
    for ids in [
        &batch.added,
        &batch.updated,
        &batch.folders_added_to,
        &batch.folders_removed_from,
    ] {
        candidates.extend_from_slice(ids);
    }
    let visible = visible_ids(state, user, distinct(&candidates)).await?;
    let translate = |ids: &[ItemId], include_if_not_found: bool| {
        let mut shown = Vec::new();
        let mut seen = HashSet::new();
        for id in distinct(ids) {
            let id = if Some(id) == roots.aggregate {
                match roots.user_root {
                    Some(user_root) => user_root,
                    None => continue,
                }
            } else if include_if_not_found || visible.contains(&id) {
                id
            } else {
                continue;
            };
            // The aggregate root may stand for a user root also listed.
            if seen.insert(id) {
                shown.push(id.as_uuid().simple().to_string());
            }
        }
        shown
    };
    let folders_changed = batch
        .folders_added_to
        .iter()
        .chain(&batch.folders_removed_from)
        .any(|id| Some(*id) != roots.aggregate);
    let collection_folders = if folders_changed {
        user_libraries(state, user, roots).await?
    } else {
        Vec::new()
    };
    Ok(LibraryUpdateInfo {
        collection_folders,
        folders_added_to: translate(&batch.folders_added_to, false),
        folders_removed_from: translate(&batch.folders_removed_from, false),
        is_empty: false,
        items_added: translate(&batch.added, false),
        items_removed: translate(&batch.removed, true),
        items_updated: translate(&batch.updated, false),
    })
}

/// Which of `ids` the user may see (`IsVisibleStandalone`).
async fn visible_ids(
    state: &AppState,
    user: &UserDetails,
    ids: Vec<ItemId>,
) -> Result<HashSet<ItemId>, ApiError> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let query = ItemQuery {
        ids,
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let ids = state.database.items().query_ids(&query).await?;
    Ok(ids.into_iter().collect())
}

/// The ids of the user's libraries (the user root's folders).
async fn user_libraries(
    state: &AppState,
    user: &UserDetails,
    roots: Roots,
) -> Result<Vec<String>, ApiError> {
    let Some(user_root) = roots.user_root else {
        return Ok(Vec::new());
    };
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(user_root)),
        is_folder: Some(true),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let items = state.database.items().query(&query).await?.items;
    Ok(items
        .into_iter()
        .map(|item| item.id.as_uuid().simple().to_string())
        .collect())
}

/// `LibraryUpdateInfo.IsEmpty`.
fn is_empty(info: &LibraryUpdateInfo) -> bool {
    info.folders_added_to.is_empty()
        && info.folders_removed_from.is_empty()
        && info.items_added.is_empty()
        && info.items_removed.is_empty()
        && info.items_updated.is_empty()
        && info.collection_folders.is_empty()
}
