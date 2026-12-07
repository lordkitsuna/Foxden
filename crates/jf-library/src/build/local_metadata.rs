//! `apply_local_metadata`: local metadata files (NFO) on a scan.
//!
//! Each built item starts from the stored item's metadata when there is
//! one (so earlier NFO values and the user's edits and locks survive a
//! rescan), else from what the build found. The item's local providers'
//! files are read when the item is new, one of them changed after the
//! item's last refresh, or a refresh forces it; the first provider in run
//! order with metadata wins and is merged the way Jellyfin's scan merges
//! local metadata; the refresh time is then set; its images replace the
//! item's earlier NFO images (`apply_nfo_artwork`). Reads run in
//! parallel, `parallelism` at once.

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

use crate::build::LocalMetadataProvider;
use crate::build::RefreshTargets;
use crate::build::ScannedItem;
use crate::build::nfo_artwork;
use crate::metadata;
use crate::metadata::MediaKind;
use crate::metadata::PersonIds;

/// How local metadata is applied.
#[derive(Debug, Clone, Copy)]
pub struct LocalMetadataOptions<'a> {
    pub person_ids: PersonIds<'a>,
    /// The library's local providers in run order (`ordered`).
    pub providers: &'a [&'a dyn LocalMetadataProvider],
    /// Files read at once (at least 1).
    pub parallelism: usize,
    /// The refresh time to record.
    pub now: DateTime<Utc>,
    /// A metadata refresh's items and options (none for a plain scan).
    pub refresh: &'a RefreshTargets,
}

/// An item's files to read: its position, each provider's file in run
/// order, and the stored refresh time one of them must be newer than.
struct SourceJob {
    index: usize,
    sources: Vec<Source>,
    newer_than: Option<DateTime<Utc>>,
}

/// A provider's file: the provider's position in the run order.
struct Source {
    provider: usize,
    path: PathBuf,
}

/// A source's text, by provider position.
struct Document {
    provider: usize,
    text: String,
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
        let mut sources = Vec::new();
        for (provider, reader) in options.providers.iter().enumerate() {
            if let Some(path) = reader.source(scanned) {
                sources.push(Source { provider, path });
            }
        }
        if sources.is_empty() {
            continue;
        }
        let previous = stored.get(&scanned.item.id);
        let forced = options
            .refresh
            .reads_nfo(scanned.item.id, previous, options.now);
        jobs.push(SourceJob {
            index,
            sources,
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
        let local = documents.get(&index).and_then(|found| {
            found.iter().find_map(|document| {
                options.providers[document.provider].read(scanned.item.kind, &document.text)
            })
        });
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

/// The documents that need reading, by item position, in run order.
async fn read_documents(jobs: Vec<SourceJob>, parallelism: usize) -> HashMap<usize, Vec<Document>> {
    let semaphore = Arc::new(Semaphore::new(parallelism.max(1)));
    let mut tasks = JoinSet::new();
    for job in jobs {
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let index = job.index;
            (index, read_if_newer(job).await)
        });
    }
    let mut documents = HashMap::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((index, found)) = joined
            && !found.is_empty()
        {
            documents.insert(index, found);
        }
    }
    documents
}

/// The job's readable sources, when one of them is newer than its
/// threshold (or it has none).
async fn read_if_newer(job: SourceJob) -> Vec<Document> {
    if let Some(threshold) = job.newer_than {
        let mut changed = false;
        for source in &job.sources {
            let modified = tokio::fs::metadata(&source.path)
                .await
                .and_then(|facts| facts.modified());
            if modified.is_ok_and(|time| DateTime::<Utc>::from(time) > threshold) {
                changed = true;
                break;
            }
        }
        if !changed {
            return Vec::new();
        }
    }
    let mut found = Vec::new();
    for source in job.sources {
        match tokio::fs::read_to_string(&source.path).await {
            Ok(text) => found.push(Document {
                provider: source.provider,
                text,
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(file = %source.path.display(), %error, "cannot read local metadata");
            }
        }
    }
    found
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
