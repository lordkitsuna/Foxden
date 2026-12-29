//! `SubscriptionSync`: one rustpiped user's subscriptions brought into
//! their library (P20.9): the feed since the last sync, older Twitch
//! broadcasts, the current form of recent and ended items, built into
//! series and episodes, their pictures kept, saved.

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
use foxden_db::Database;
use foxden_db::ItemAncestors;
use foxden_db::RustpipedAccount;
use foxden_images::ImageFacts;
use foxden_library::build;
use foxden_library::build::BuildContext;
use foxden_library::build::ScannedItem;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::FeedCursor;
use crate::FeedStart;
use crate::LiveChannel;
use crate::MAX_FEED_PAGE;
use crate::MAX_LOOKUP;
use crate::RemoteImageFetcher;
use crate::RemoteItem;
use crate::RemoteItemKey;
use crate::RemoteItemKind;
use crate::RemoteService;
use crate::RustpipedClient;
use crate::RustpipedError;
use crate::RustpipedOrigin;
use crate::TwitchLogin;
use crate::live_broadcasts;
use crate::remote_paths;
use crate::subscription_builders;
use crate::subscription_items;
use crate::subscription_items::SubscriptionInput;
use crate::subscription_items::SubscriptionItems;
use crate::twitch_channel;
use crate::twitch_channel::TwitchChannel;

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

/// Why a subscription sync failed.
#[derive(Debug, thiserror::Error)]
pub enum SubscriptionSyncError {
    /// rustpiped refused or could not be reached.
    #[error(transparent)]
    Rustpiped(#[from] RustpipedError),
    /// The database failed.
    #[error("database: {0}")]
    Database(#[from] foxden_db::Error),
}

/// One user's sync: what it reads and where it writes.
pub struct SubscriptionSync<'a> {
    pub database: &'a Database,
    /// A client with the user's key.
    pub client: &'a RustpipedClient,
    pub account: &'a RustpipedAccount,
    /// Builds the items; its library is the link's.
    pub context: &'a BuildContext<'a>,
    /// `MetadataCountryCode`, for age ratings.
    pub country: &'a str,
    /// Where pictures are kept for good.
    pub pictures: &'a Path,
    pub images: &'a Arc<RemoteImageFetcher>,
}

/// What a sync did, for its caller to record and tell.
pub struct SyncedSubscriptions {
    /// Items added, changed and removed.
    pub changes: LibraryChanges,
    /// Where the next sync's feed goes on.
    pub cursor: Option<FeedCursor>,
    /// The broadcasts live now.
    pub live: Vec<LiveChannel>,
    /// Channels subscribed to.
    pub channels: usize,
    /// Items read from the feed and lookups.
    pub feed_items: usize,
}

impl SubscriptionSync<'_> {
    /// Syncs the subscriptions and saves the library's items; none when
    /// rustpiped lists no subscriptions while the library has series
    /// (then nothing changes).
    ///
    /// # Errors
    /// rustpiped (before the feed's first page is read) or the database
    /// fails.
    ///
    /// # Panics
    /// When `build::library_items` makes no folder for the library, which
    /// it always does.
    pub async fn run(self) -> Result<Option<SyncedSubscriptions>, SubscriptionSyncError> {
        let user_id = self.account.user_id;
        let now = self.context.now;
        let client = self.client;
        let channels = client.subscriptions().await?;
        let live = client.live().await?;
        let stored = stored_items(self.database, self.context.library.id).await?;
        if channels.is_empty() && stored.iter().any(|item| item.kind == ItemKind::Series) {
            // Every channel gone at once is likelier a fault than a choice:
            // removing them would lose what the feed will not send again.
            tracing::warn!(user = %user_id, "rustpiped listed no subscriptions; nothing synced");
            return Ok(None);
        }
        let mut feed = read_feed(client, self.account, now).await?;
        let folder = build::library_items(self.context, &[])
            .into_iter()
            .find(|scanned| scanned.item.kind == ItemKind::CollectionFolder)
            .expect("library_items makes the library's folder");
        // New Twitch channels' older saved broadcasts, as far back as the
        // first sync reaches for YouTube.
        let new_twitch =
            twitch_channel::uncatalogued_twitch(self.context, user_id, &channels, &stored);
        let catalogue =
            read_catalogues(client, &new_twitch, now - TimeDelta::days(FIRST_SYNC_DAYS)).await;
        feed.items.extend(catalogue.items);
        // The current form of recent episodes (their flags, learned since)
        // and of ended broadcasts (saved or not), after the feed's.
        let rechecks =
            subscription_items::recheck_keys(&stored, now - TimeDelta::days(RECHECK_DAYS));
        let ended = live_broadcasts::ended_broadcasts(&stored, &live);
        let mut asked = ended.clone();
        asked.extend_from_slice(&rechecks[..rechecks.len().min(MAX_RECHECKS)]);
        let current = look_up(client, &asked, user_id).await;
        // An ended broadcast rustpiped still holds as live waits for the
        // next sync, as does one it was not asked about (a lookup that
        // failed); any other answer (or none) settles it. The ended ones
        // come first in `asked`.
        let settled: HashSet<RemoteItemKey> = ended
            .into_iter()
            .take(current.answered)
            .filter(|key| {
                !current
                    .items
                    .iter()
                    .any(|item| item.kind == RemoteItemKind::Live && item.key() == *key)
            })
            .collect();
        feed.items.extend(current.items);
        let before: HashMap<ItemId, Item> =
            stored.iter().map(|item| (item.id, item.clone())).collect();
        let mut built = SubscriptionItems::build(SubscriptionInput {
            context: self.context,
            library: &folder,
            owner: user_id,
            channels: &channels,
            stored,
            feed: &feed.items,
            live: &live,
            country: self.country,
            settled: &settled,
            catalogued: &catalogue.channels,
        });
        let origin = client.origin();
        keep_pictures(self.images, self.pictures, &origin, &mut built.items).await;
        let changes = changes(&before, &built);
        save(self.database, &built, &before).await?;
        Ok(Some(SyncedSubscriptions {
            changes,
            cursor: feed.cursor,
            live,
            channels: channels.len(),
            feed_items: feed.items.len(),
        }))
    }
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
) -> Result<FeedRead, SubscriptionSyncError> {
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

/// What `look_up` heard.
struct LookedUp {
    /// The items rustpiped holds.
    items: Vec<RemoteItem>,
    /// How many of the keys, from the first, rustpiped was asked about
    /// and answered for (all of them unless a lookup failed).
    answered: usize,
}

/// The current feed form of the items `keys` name, as far as rustpiped
/// answers: a failed lookup is logged and leaves them as they are.
async fn look_up(client: &RustpipedClient, keys: &[RemoteItemKey], user_id: Uuid) -> LookedUp {
    let mut looked_up = LookedUp {
        items: Vec::new(),
        answered: 0,
    };
    for chunk in keys.chunks(MAX_LOOKUP) {
        match client.feed_items(chunk).await {
            Ok(lookup) => {
                looked_up.items.extend(lookup.items);
                looked_up.answered += chunk.len();
            }
            Err(error) => {
                tracing::warn!(user = %user_id, %error, "a rustpiped lookup failed");
                break;
            }
        }
    }
    looked_up
}

/// The library's stored items, its folder left out.
async fn stored_items(
    database: &Database,
    library_id: ItemId,
) -> Result<Vec<Item>, SubscriptionSyncError> {
    let items = database.items();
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
    database: &Database,
    built: &SubscriptionItems,
    before: &HashMap<ItemId, Item>,
) -> Result<(), SubscriptionSyncError> {
    let items = database.items();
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
/// downloading those not there yet (at most `MAX_PICTURES`, only from
/// `origin`); one that fails keeps its address, for the next sync.
async fn keep_pictures(
    fetcher: &Arc<RemoteImageFetcher>,
    folder: &Path,
    origin: &RustpipedOrigin,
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
                    .is_some_and(remote_paths::is_live_path)
                || !seen.insert(image.path.clone())
            {
                continue;
            }
            let kept_before = RemoteImageFetcher::kept_in(folder, &image.path).or_else(|| {
                RemoteImageFetcher::kept_in(folder, subscription_builders::first_url(&image.path))
            });
            match kept_before {
                Some(path) => {
                    kept.insert(image.path.clone(), KeptPicture { path, facts: None });
                }
                None => wanted.push(image.path.clone()),
            }
        }
    }
    wanted.truncate(MAX_PICTURES);
    kept.extend(download(fetcher, folder, origin, wanted).await);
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

/// Downloads `urls` (from `origin`) and copies each into `folder`;
/// those that worked.
async fn download(
    fetcher: &Arc<RemoteImageFetcher>,
    folder: &Path,
    origin: &RustpipedOrigin,
    urls: Vec<String>,
) -> Vec<(String, KeptPicture)> {
    let mut done = Vec::new();
    let mut running = JoinSet::new();
    let mut waiting = urls.into_iter();
    let mut failed = 0_usize;
    let mut first_error: Option<String> = None;
    loop {
        while running.len() < PICTURE_FETCHES
            && let Some(url) = waiting.next()
        {
            let fetcher = Arc::clone(fetcher);
            let folder = folder.to_path_buf();
            let origin = origin.clone();
            running.spawn(async move {
                // rustpiped's addresses: the administrator set it up.
                let fetched = fetcher
                    .fetch_from(&url, &origin)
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
                tracing::debug!(%error, "a rustpiped picture could not be kept");
                failed += 1;
                first_error.get_or_insert(error);
            }
            Some(Err(error)) => tracing::warn!(%error, "a picture download task failed"),
            None => break,
        }
    }
    // One line per sync, not one per picture: rustpiped being down would
    // otherwise write a thousand.
    if let Some(error) = first_error {
        tracing::warn!(failed, %error, "rustpiped pictures could not be kept; the next sync tries again");
    }
    done
}
