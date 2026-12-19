//! Syncing linked users' rustpiped subscriptions into their libraries
//! (ADR 0010, P20.9c): the channels, then the feed from the stored
//! cursor, as `SubscriptionItems` lays them out. Pictures are downloaded
//! into `<metadata>/rustpiped` during the sync, as rustpiped's addresses
//! do not last; one that fails keeps its address and is tried again.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ItemAncestors;
use foxden_db::RustpipedAccount;
use foxden_images::ImageFacts;
use foxden_library::build;
use foxden_library::build::BuildContext;
use foxden_library::build::ScannedItem;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;
use foxden_providers::FeedCursor;
use foxden_providers::FeedStart;
use foxden_providers::LiveChannel;
use foxden_providers::MAX_FEED_PAGE;
use foxden_providers::MAX_LOOKUP;
use foxden_providers::RemoteImageFetcher;
use foxden_providers::RemoteItem;
use foxden_providers::RemoteItemKey;
use foxden_providers::RemoteItemKind;
use foxden_providers::RemoteService;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use foxden_providers::RustpipedKey;
use foxden_providers::TwitchLogin;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;
use crate::ConfigError;
use crate::items::collection_routes;
use crate::rustpiped::rustpiped_history;
use crate::rustpiped::rustpiped_routes;
use crate::rustpiped::subscription_items;
use crate::rustpiped::subscription_items::SubscriptionInput;
use crate::rustpiped::subscription_items::SubscriptionItems;
use crate::rustpiped::subscription_items::TwitchChannel;

/// How far back the first sync of a link reaches.
const FIRST_SYNC_DAYS: i64 = 90;
/// Overlap with the last sync when there is no cursor to go on from.
const SINCE_OVERLAP: TimeDelta = TimeDelta::hours(1);
/// The most feed pages one sync reads; the next sync goes on.
const MAX_PAGES: usize = 50;
/// The most pictures one sync downloads; the next sync goes on.
const MAX_PICTURES: usize = 1000;
/// Pictures downloaded at once.
const PICTURE_FETCHES: usize = 6;
/// Rows saved per statement batch.
const SAVE_CHUNK: usize = 500;
/// How far back episodes' flags are rechecked (rustpiped learns them as
/// videos are opened, mostly when new).
const RECHECK_DAYS: i64 = 14;
/// The most episodes rechecked per sync.
const MAX_RECHECKS: usize = 500;
/// The most pages of a Twitch channel's saved broadcasts read (30 each).
const MAX_CATALOGUE_PAGES: usize = 10;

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
pub type LiveSeen = std::sync::Mutex<HashMap<Uuid, BTreeSet<String>>>;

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
    let now = Utc::now();
    let channels = client.subscriptions().await?;
    let live = client.live().await?;
    let stored = stored_items(state, library_id).await?;
    if channels.is_empty() && stored.iter().any(|item| item.kind == ItemKind::Series) {
        // Every channel gone at once is likelier a fault than a choice:
        // removing them would lose what the feed will not send again.
        tracing::warn!(user = %user_id, "rustpiped listed no subscriptions; nothing synced");
        return Ok(());
    }
    let mut feed = read_feed(&client, &account, now).await?;
    let sort = collection_routes::sort_settings(state);
    let context = BuildContext {
        data_dir: &state.environment.paths.data_dir,
        path_case: collection_routes::path_case(state),
        sort: &sort,
        library: &library,
        now,
        content_types: &[],
        metadata_language: "",
    };
    let folder = build::library_items(&context, &[])
        .into_iter()
        .find(|scanned| scanned.item.kind == ItemKind::CollectionFolder)
        .expect("library_items makes the library's folder");
    // New Twitch channels' older saved broadcasts, as far back as the
    // first sync reaches for YouTube.
    let new_twitch = subscription_items::uncatalogued_twitch(&context, user_id, &channels, &stored);
    let catalogue =
        read_catalogues(&client, &new_twitch, now - TimeDelta::days(FIRST_SYNC_DAYS)).await;
    feed.items.extend(catalogue.items);
    // The current form of recent episodes (their flags, learned since)
    // and of ended broadcasts (saved or not), after the feed's.
    let rechecks = subscription_items::recheck_keys(&stored, now - TimeDelta::days(RECHECK_DAYS));
    let ended = subscription_items::ended_broadcasts(&stored, &live);
    let mut asked = ended.clone();
    asked.extend_from_slice(&rechecks[..rechecks.len().min(MAX_RECHECKS)]);
    let current = look_up(&client, &asked, user_id).await;
    // An ended broadcast rustpiped still holds as live waits for the
    // next sync; any other answer (or none) settles it.
    let settled: HashSet<RemoteItemKey> = ended
        .into_iter()
        .filter(|key| {
            !current
                .iter()
                .any(|item| item.kind == RemoteItemKind::Live && item.key() == *key)
        })
        .collect();
    feed.items.extend(current);
    let before: HashMap<ItemId, Item> = stored.iter().map(|item| (item.id, item.clone())).collect();
    let mut built = SubscriptionItems::build(SubscriptionInput {
        context: &context,
        library: &folder,
        owner: user_id,
        channels: &channels,
        stored,
        feed: &feed.items,
        live: &live,
        country: &state.config.server().metadata_country_code,
        settled: &settled,
        catalogued: &catalogue.channels,
    });
    let pictures = state.environment.paths.metadata_dir().join("rustpiped");
    keep_pictures(&state.remote_images, &pictures, &mut built.items).await;
    let changes = changes(&before, &built);
    save(state, &built, &before).await?;
    if !changes.is_empty() {
        // Only the owner's clients hear of it (filtered per user); no
        // server events, which plugins and webhooks would receive.
        state.feeds.library_changes.record(&state.config, &changes);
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
            feed.cursor.as_ref().map(FeedCursor::as_str),
            now,
            history_pulled_at,
        )
        .await?;
    state
        .rustpiped
        .live_seen
        .lock()
        .expect("the live list is not poisoned")
        .insert(user_id, live_ids(&live));
    tracing::info!(
        user = %user_id,
        channels = channels.len(),
        feed_items = feed.items.len(),
        added = changes.added.len(),
        updated = changes.updated.len(),
        removed = changes.removed.len(),
        "rustpiped subscriptions synced"
    );
    Ok(())
}

/// The feed read in a sync, and where the next one goes on.
struct FeedRead {
    items: Vec<RemoteItem>,
    cursor: Option<FeedCursor>,
}

/// The feed since the last sync: from the stored cursor, else (none, or
/// one rustpiped no longer knows) from a time. A failure after the first
/// page keeps what was read; the next sync goes on from there.
async fn read_feed(
    client: &RustpipedClient,
    account: &RustpipedAccount,
    now: DateTime<Utc>,
) -> Result<FeedRead, SyncError> {
    let since = account.synced_at.map_or_else(
        || now - TimeDelta::days(FIRST_SYNC_DAYS),
        |synced| synced - SINCE_OVERLAP,
    );
    let stored = account.feed_cursor.clone().map(FeedCursor::new);
    let mut start = stored
        .clone()
        .map_or(FeedStart::Since(since), FeedStart::After);
    let mut read = FeedRead {
        items: Vec::new(),
        cursor: stored,
    };
    let mut pages = 0;
    while pages < MAX_PAGES {
        pages += 1;
        let page = match client.feed_page(&start, MAX_FEED_PAGE).await {
            Ok(page) => page,
            Err(RustpipedError::BadRequest { .. }) if matches!(start, FeedStart::After(_)) => {
                tracing::info!(user = %account.user_id, "rustpiped refused the feed cursor; reading from a time");
                start = FeedStart::Since(since);
                read.cursor = None;
                continue;
            }
            Err(error) if !read.items.is_empty() => {
                tracing::warn!(user = %account.user_id, %error, "a feed page failed; keeping the pages read");
                break;
            }
            Err(error) => return Err(error.into()),
        };
        read.items.extend(page.items);
        let Some(next) = page.next_cursor else {
            break;
        };
        read.cursor = Some(next.clone());
        start = FeedStart::After(next);
    }
    Ok(read)
}

/// Older saved broadcasts of Twitch channels, read once per channel.
struct Catalogues {
    /// Their VODs since the first sync's start, as feed items.
    items: Vec<RemoteItem>,
    /// The channels (`twitch:<id>`) read to the end (or that rustpiped
    /// does not know): not read again.
    channels: HashSet<String>,
}

/// Each channel's saved broadcasts back to `since` (at most
/// `MAX_CATALOGUE_PAGES` pages); a channel whose list fails is read
/// again at the next sync.
async fn read_catalogues(
    client: &RustpipedClient,
    channels: &[TwitchChannel],
    since: DateTime<Utc>,
) -> Catalogues {
    let mut catalogues = Catalogues {
        items: Vec::new(),
        channels: HashSet::new(),
    };
    for channel in channels {
        let login = TwitchLogin::new(channel.login.clone());
        let mut cursor: Option<String> = None;
        let mut read = true;
        for _ in 0..MAX_CATALOGUE_PAGES {
            let page = match client.twitch_vods(&login, cursor.as_deref()).await {
                Ok(page) => page,
                // No such channel (any longer): nothing to read.
                Err(RustpipedError::NotFound { .. }) => break,
                Err(error) => {
                    tracing::warn!(channel = %channel.login, %error, "a Twitch channel's VODs cannot be read");
                    read = false;
                    break;
                }
            };
            let mut older = false;
            for vod in page.items {
                if vod.created_at.is_some_and(|created| created < since) {
                    older = true;
                    continue;
                }
                catalogues.items.push(vod.to_remote_item(&channel.id));
            }
            cursor = page.next_cursor;
            if older || cursor.is_none() {
                break;
            }
        }
        if read {
            catalogues.channels.insert(format!(
                "{}:{}",
                RemoteService::Twitch.as_str(),
                channel.id
            ));
        }
    }
    catalogues
}

/// The current feed form of the items `keys` name, as far as rustpiped
/// answers: a failed lookup is logged and leaves them as they are.
async fn look_up(
    client: &RustpipedClient,
    keys: &[RemoteItemKey],
    user_id: Uuid,
) -> Vec<RemoteItem> {
    let mut found = Vec::new();
    for chunk in keys.chunks(MAX_LOOKUP) {
        match client.feed_items(chunk).await {
            Ok(lookup) => found.extend(lookup.items),
            Err(error) => {
                tracing::warn!(user = %user_id, %error, "a rustpiped lookup failed");
                break;
            }
        }
    }
    found
}

/// The library's stored items, its folder left out.
async fn stored_items(state: &AppState, library_id: ItemId) -> Result<Vec<Item>, SyncError> {
    let items = state.database.items();
    let ids: Vec<ItemId> = items
        .library_item_ids(library_id)
        .await?
        .into_iter()
        .filter(|id| *id != library_id)
        .collect();
    Ok(items.get_many(&ids).await?)
}

/// What the sync adds, changes and removes, for clients.
fn changes(before: &HashMap<ItemId, Item>, built: &SubscriptionItems) -> LibraryChanges {
    let mut changes = LibraryChanges::default();
    for scanned in &built.items {
        match before.get(&scanned.item.id) {
            None => changes.added.push(ChangedItem::from_item(&scanned.item)),
            Some(stored) if *stored != scanned.item => {
                changes.updated.push(ChangedItem::from_item(&scanned.item));
            }
            Some(_) => {}
        }
    }
    for id in &built.removed {
        if let Some(stored) = before.get(id) {
            changes.removed.push(ChangedItem::from_item(stored));
        }
    }
    changes
}

/// Deletes the removed items and saves the new and changed ones.
async fn save(
    state: &AppState,
    built: &SubscriptionItems,
    before: &HashMap<ItemId, Item>,
) -> Result<(), SyncError> {
    let items = state.database.items();
    items.delete_many(&built.removed).await?;
    let changed: Vec<&ScannedItem> = built
        .items
        .iter()
        .filter(|scanned| before.get(&scanned.item.id) != Some(&scanned.item))
        .collect();
    for chunk in changed.chunks(SAVE_CHUNK) {
        let rows: Vec<Item> = chunk.iter().map(|scanned| scanned.item.clone()).collect();
        items.save_many(&rows).await?;
        let ancestors: Vec<ItemAncestors> = chunk
            .iter()
            .map(|scanned| ItemAncestors {
                item: scanned.item.id,
                ancestors: scanned.ancestors.clone(),
            })
            .collect();
        items.save_ancestors(&ancestors).await?;
    }
    Ok(())
}

/// A picture kept for good: its file and what it shows.
struct KeptPicture {
    path: PathBuf,
    facts: Option<ImageFacts>,
}

/// Points the items' rustpiped pictures at their copies in `folder`,
/// downloading those not there yet (at most `MAX_PICTURES`); one that
/// fails keeps its address, for the next sync.
async fn keep_pictures(
    fetcher: &Arc<RemoteImageFetcher>,
    folder: &Path,
    items: &mut [ScannedItem],
) {
    let mut kept: HashMap<String, KeptPicture> = HashMap::new();
    let mut wanted: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for scanned in items.iter() {
        for image in &scanned.item.images {
            // Live previews change every few minutes: shown, not kept.
            if image.source != ImageSource::Remote
                || Path::new(&image.path).is_absolute()
                || scanned
                    .item
                    .path
                    .as_deref()
                    .is_some_and(subscription_items::is_live_path)
                || !seen.insert(image.path.clone())
            {
                continue;
            }
            match RemoteImageFetcher::kept_in(folder, &image.path) {
                Some(path) => {
                    kept.insert(image.path.clone(), KeptPicture { path, facts: None });
                }
                None => wanted.push(image.path.clone()),
            }
        }
    }
    wanted.truncate(MAX_PICTURES);
    kept.extend(download(fetcher, folder, wanted).await);
    for scanned in items.iter_mut() {
        for image in &mut scanned.item.images {
            let Some(picture) = kept.get(&image.path) else {
                continue;
            };
            image.path = picture.path.to_string_lossy().into_owned();
            if let Some(facts) = &picture.facts {
                image.width = i32::try_from(facts.width).unwrap_or(0);
                image.height = i32::try_from(facts.height).unwrap_or(0);
                image.blurhash = Some(facts.blurhash.clone());
            }
        }
    }
}

/// Downloads `urls` and copies each into `folder`; those that worked.
async fn download(
    fetcher: &Arc<RemoteImageFetcher>,
    folder: &Path,
    urls: Vec<String>,
) -> Vec<(String, KeptPicture)> {
    let mut done = Vec::new();
    let mut running = JoinSet::new();
    let mut waiting = urls.into_iter();
    loop {
        while running.len() < PICTURE_FETCHES
            && let Some(url) = waiting.next()
        {
            let fetcher = Arc::clone(fetcher);
            let folder = folder.to_path_buf();
            running.spawn(async move {
                let fetched = fetcher
                    .fetch(&url)
                    .await
                    .map_err(|error| error.to_string())?;
                let name = fetched
                    .path
                    .file_name()
                    .ok_or("a cached picture has a name")?;
                let hash = foxden_core::md5_guid(&url).simple().to_string();
                let path = folder.join(&hash[..1]).join(name);
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                tokio::fs::copy(&fetched.path, &path)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>((
                    url,
                    KeptPicture {
                        path,
                        facts: fetched.facts,
                    },
                ))
            });
        }
        match running.join_next().await {
            Some(Ok(Ok(picture))) => done.push(picture),
            Some(Ok(Err(error))) => {
                tracing::debug!(%error, "a rustpiped picture could not be kept")
            }
            Some(Err(error)) => tracing::warn!(%error, "a picture download task failed"),
            None => break,
        }
    }
    done
}
