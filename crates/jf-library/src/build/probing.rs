//! `probe_media`: media facts (run time, container, bit rate, picture
//! size) and, for tracks, embedded tags on a scan.
//!
//! A file whose size and write time match the stored item's is not read
//! again: its stored facts are kept (its tags already reached the stored
//! metadata). New and changed files are probed with jf-probe on blocking
//! threads, `parallelism` at once. Tags of a new track replace the
//! folder-based values (Jellyfin's refresh of a new item); a changed
//! track's tags merge as a scan does. Files jf-probe cannot read natively
//! keep no media facts until the ffprobe fallback exists (ADR 0009).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use jf_core::FileData;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::MediaInfo;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_probe::ProbeResult;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::build::ScannedItem;
use crate::metadata;
use crate::metadata::AudioTagOptions;
use crate::metadata::PersonIds;
use crate::metadata::Refresh;

/// How probing runs.
#[derive(Debug, Clone)]
pub struct ProbeOptions<'a> {
    /// Files probed at once (at least 1).
    pub parallelism: usize,
    /// From the library options.
    pub tag_options: AudioTagOptions,
    pub person_ids: PersonIds<'a>,
}

/// What a probe found.
struct Probed {
    info: MediaInfo,
    result: ProbeResult,
}

/// Probes the new and changed media files of `items`; `stored` holds the
/// items already in the database, by id.
pub async fn probe_media(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    options: &ProbeOptions<'_>,
) {
    let mut jobs = Vec::new();
    for (index, scanned) in items.iter_mut().enumerate() {
        let item = &mut scanned.item;
        let Some(media) = probed_item(item) else {
            continue;
        };
        let previous = stored.get(&item.id).and_then(|stored| stored.file.as_ref());
        match previous {
            Some(previous) if unchanged(previous, item.file.as_ref()) => keep_facts(item, previous),
            _ => {
                if let Some(path) = &item.path {
                    jobs.push((index, PathBuf::from(path), media));
                }
            }
        }
    }
    let probed = run_probes(jobs, options.parallelism).await;
    for (index, found) in probed {
        let scanned = &mut items[index];
        let is_new = !stored.contains_key(&scanned.item.id);
        apply_probe(&mut scanned.item, &found, is_new, options);
    }
}

fn probed_item(item: &Item) -> Option<ProbedItem> {
    match item.media_type? {
        MediaType::Audio => Some(ProbedItem::Audio),
        MediaType::Video => Some(ProbedItem::Video),
        _ => None,
    }
}

/// Same size and write time as stored.
fn unchanged(previous: &FileData, current: Option<&FileData>) -> bool {
    current.is_some_and(|current| {
        current.size == previous.size && current.file_modified == previous.file_modified
    })
}

/// Keeps the stored probe facts for an unchanged file.
fn keep_facts(item: &mut Item, previous: &FileData) {
    if let Some(file) = &mut item.file {
        file.container.clone_from(&previous.container);
        file.width = previous.width;
        file.height = previous.height;
        file.total_bitrate = previous.total_bitrate;
    }
}

async fn run_probes(
    jobs: Vec<(usize, PathBuf, ProbedItem)>,
    parallelism: usize,
) -> Vec<(usize, Probed)> {
    let semaphore = Arc::new(Semaphore::new(parallelism.max(1)));
    let mut tasks = JoinSet::new();
    for (index, path, media) in jobs {
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let probed = tokio::task::spawn_blocking(move || probe(&path, media)).await;
            probed.ok().flatten().map(|probed| (index, probed))
        });
    }
    let mut found = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(Some(probed)) = joined {
            found.push(probed);
        }
    }
    found
}

fn probe(path: &std::path::Path, media: ProbedItem) -> Option<Probed> {
    match jf_probe::probe_file(path) {
        Ok(result) => {
            let file = ProbedFile {
                item: media,
                video_type: None,
                path,
            };
            let info = jf_probe::media_info(&result, &file);
            Some(Probed { info, result })
        }
        Err(error) => {
            tracing::warn!(file = %path.display(), %error, "cannot probe media file");
            None
        }
    }
}

fn apply_probe(item: &mut Item, probed: &Probed, is_new: bool, options: &ProbeOptions<'_>) {
    let info = &probed.info;
    item.run_time_ticks = info.run_time_ticks.or(item.run_time_ticks);
    if let Some(file) = &mut item.file {
        file.container.clone_from(&info.container);
        file.total_bitrate = info.bitrate;
        let video = info
            .streams
            .iter()
            .find(|stream| stream.kind == MediaStreamType::Video);
        file.width = video.and_then(|stream| stream.video.width);
        file.height = video.and_then(|stream| stream.video.height);
    }
    if item.media_type == Some(MediaType::Audio) && item.extra_type.is_none() {
        let track = metadata::atl_track(&probed.result.raw_tags);
        let tags = metadata::read_audio_tags(&track, &info.metadata, &options.tag_options);
        let mut merged = metadata::item_metadata(item);
        let refresh = if is_new {
            Refresh::ReplaceAll
        } else {
            Refresh::Scan
        };
        metadata::apply_audio_tags(&mut merged, &tags, refresh);
        metadata::set_item_metadata(item, &merged, &options.person_ids);
    }
}
