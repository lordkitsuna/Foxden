//! `apply_local_metadata`: NFO files on a scan.
//!
//! Each built item starts from the stored item's metadata when there is
//! one (so earlier NFO values and the user's edits and locks survive a
//! rescan), else from what the build found. The item's NFO is read when
//! the item is new or the NFO changed after the item's last refresh, and
//! merged the way Jellyfin's scan merges local metadata; the refresh time
//! is then set; a read NFO's images replace the item's earlier NFO images
//! (`apply_nfo_artwork`). Reads run in parallel, `parallelism` at once.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::build::RefreshTargets;
use crate::build::ScannedItem;
use crate::build::nfo_artwork;
use crate::metadata;
use crate::metadata::ItemMetadata;
use crate::metadata::MediaKind;
use crate::metadata::NfoImage;
use crate::metadata::PersonIds;

/// How local metadata is applied.
#[derive(Debug, Clone, Copy)]
pub struct LocalMetadataOptions<'a> {
    pub person_ids: PersonIds<'a>,
    /// NFO files read at once (at least 1).
    pub parallelism: usize,
    /// The refresh time to record.
    pub now: DateTime<Utc>,
    /// A metadata refresh's items and options (none for a plain scan).
    pub refresh: &'a RefreshTargets,
}

/// An NFO to read: the item's position, the file, and the stored refresh
/// time it must be newer than.
struct NfoJob {
    index: usize,
    path: PathBuf,
    newer_than: Option<DateTime<Utc>>,
}

/// Applies stored and NFO metadata to `items`; `stored` holds the items
/// already in the database, by id.
pub async fn apply_local_metadata(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    options: &LocalMetadataOptions<'_>,
) {
    let mut jobs = Vec::new();
    for (index, scanned) in items.iter().enumerate() {
        let Some(path) = &scanned.nfo else {
            continue;
        };
        let previous = stored.get(&scanned.item.id);
        let forced = options
            .refresh
            .reads_nfo(scanned.item.id, previous, options.now);
        jobs.push(NfoJob {
            index,
            path: path.clone(),
            newer_than: previous.filter(|_| !forced).map(|item| {
                item.dates
                    .date_last_refreshed
                    .unwrap_or(DateTime::<Utc>::MIN_UTC)
            }),
        });
    }
    let documents = read_documents(jobs, options.parallelism).await;
    for (index, scanned) in items.iter_mut().enumerate() {
        let previous = stored.get(&scanned.item.id);
        let mut merged = metadata::item_metadata(previous.unwrap_or(&scanned.item));
        let mut refreshed = previous.and_then(|item| item.dates.date_last_refreshed);
        let kind = media_kind(scanned.item.kind);
        let replacing = previous.is_some() && options.refresh.replaces_metadata(scanned.item.id);
        let local = documents
            .get(&index)
            .map(|document| parse(scanned.item.kind, document));
        if replacing {
            let built = metadata::item_metadata(&scanned.item);
            let source = local.as_ref().map(|local| &local.metadata);
            metadata::replace_local_metadata(&mut merged, source, &built, kind);
            refreshed = Some(options.now);
        } else if let Some(local) = &local {
            metadata::apply_local_metadata(&mut merged, Some(&local.metadata), kind);
        }
        if let Some(local) = &local {
            nfo_artwork::apply_nfo_artwork(&mut scanned.item, &local.images, options.now);
            refreshed = Some(options.now);
        }
        metadata::set_item_metadata(&mut scanned.item, &merged, &options.person_ids);
        scanned.item.dates.date_last_refreshed = refreshed;
    }
}

/// The NFO documents that need reading, by item position.
async fn read_documents(jobs: Vec<NfoJob>, parallelism: usize) -> HashMap<usize, String> {
    let semaphore = Arc::new(Semaphore::new(parallelism.max(1)));
    let mut tasks = JoinSet::new();
    for job in jobs {
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            read_if_newer(job).await
        });
    }
    let mut documents = HashMap::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(Some((index, document))) = joined {
            documents.insert(index, document);
        }
    }
    documents
}

async fn read_if_newer(job: NfoJob) -> Option<(usize, String)> {
    if let Some(threshold) = job.newer_than {
        let modified = tokio::fs::metadata(&job.path).await.ok()?.modified().ok()?;
        if DateTime::<Utc>::from(modified) <= threshold {
            return None;
        }
    }
    match tokio::fs::read_to_string(&job.path).await {
        Ok(document) => Some((job.index, document)),
        Err(error) => {
            tracing::warn!(nfo = %job.path.display(), %error, "cannot read NFO");
            None
        }
    }
}

/// What an NFO gives an item.
struct ParsedNfo {
    metadata: ItemMetadata,
    images: Vec<NfoImage>,
}

/// The NFO reader for the item's kind.
fn parse(kind: ItemKind, document: &str) -> ParsedNfo {
    match kind {
        ItemKind::Movie | ItemKind::Video | ItemKind::MusicVideo => {
            let nfo = metadata::read_movie(document);
            ParsedNfo {
                metadata: ItemMetadata::from_movie(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Series => {
            let nfo = metadata::read_series(document);
            ParsedNfo {
                metadata: ItemMetadata::from_series(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Season => {
            let nfo = metadata::read_season(document);
            ParsedNfo {
                metadata: ItemMetadata::from_season(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Episode => {
            let nfo = metadata::read_episode(document);
            ParsedNfo {
                metadata: ItemMetadata::from_episode(&nfo),
                images: nfo.common.images,
            }
        }
        _ => {
            let nfo = metadata::read_item_nfo(document);
            ParsedNfo {
                metadata: ItemMetadata::from_nfo(&nfo),
                images: nfo.images,
            }
        }
    }
}

fn media_kind(kind: ItemKind) -> MediaKind {
    match kind {
        ItemKind::Movie
        | ItemKind::Video
        | ItemKind::MusicVideo
        | ItemKind::Episode
        | ItemKind::Audio => MediaKind::AudioOrVideo,
        _ => MediaKind::Other,
    }
}
