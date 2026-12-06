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
//! Pictures embedded in a probed file become its images
//! (`audio_cover`, `video_images`), and the probe hook runs on each probed
//! file (`ProbeHook`: the server's subtitle extraction, ADR 0021).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use jf_core::FileData;
use jf_core::ImageSource;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemImage;
use jf_core::MediaInfo;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_db::ItemKeyframes;
use jf_db::ItemMedia;
use jf_probe::ProbeResult;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::build::ScannedItem;
use crate::build::audio_cover;
use crate::build::extracted_image::ExtractedImage;
use crate::build::probe_hook::ProbeHook;
use crate::build::probe_hook::ProbedMedia;
use crate::build::video_images;
use crate::metadata;
use crate::metadata::AudioTagOptions;
use crate::metadata::PersonIds;
use crate::metadata::Refresh;

/// The most keyframes stored for a file (about an hour of all-intra
/// video at 24 frames a second); more give none, and HLS falls back to
/// equal segments, which a stream of keyframes cuts exactly anyway.
const KEYFRAME_LIMIT: usize = 100_000;

/// How probing runs.
#[derive(Debug, Clone)]
pub struct ProbeOptions<'a> {
    /// Extracted cover art goes below it (`extracted-audio-images`).
    pub cache_dir: &'a std::path::Path,
    /// Files probed at once (at least 1).
    pub parallelism: usize,
    /// From the library options.
    pub tag_options: AudioTagOptions,
    pub person_ids: PersonIds<'a>,
    /// Run on each probed file.
    pub hook: Option<&'a ProbeHook>,
}

/// A file to probe.
struct ProbeJob {
    /// Its item's position in the scan.
    index: usize,
    item: ItemId,
    path: PathBuf,
    media: ProbedItem,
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
                    jobs.push(ProbeJob {
                        index,
                        item: item.id,
                        path: PathBuf::from(path),
                        media,
                    });
                }
            }
        }
    }
    let probed = run_probes(jobs, options.parallelism, options.hook).await;
    let mut extracted = Vec::new();
    for (index, found) in probed {
        let scanned = &mut items[index];
        let item = &mut scanned.item;
        let is_new = !stored.contains_key(&item.id);
        apply_probe(item, &found, is_new, options);
        // A reprobed file's pictures replace those carried over.
        item.images
            .retain(|image| image.source != ImageSource::Embedded);
        for image in embedded_images(item, &found, options.cache_dir) {
            extracted.push(Extracted { index, image });
        }
        scanned.keyframes = Some(ItemKeyframes {
            item: item.id,
            keyframes: found
                .result
                .keyframes
                .filter(|data| data.keyframe_ticks.len() <= KEYFRAME_LIMIT),
        });
        let info = found.info;
        scanned.media = Some(ItemMedia {
            item: item.id,
            streams: info.streams,
            chapters: info.chapters,
            attachments: info.attachments,
        });
    }
    for saved in save_images(extracted).await {
        // An uploaded image of the kind wins (ADR 0018).
        let images = &mut items[saved.index].item.images;
        if !images.iter().any(|image| image.kind == saved.image.kind) {
            images.push(saved.image);
        }
    }
}

/// A picture of the item at `index` in the scan.
struct Extracted<T> {
    index: usize,
    image: T,
}

/// The pictures embedded in a probed file to save as its images.
fn embedded_images(item: &Item, probed: &Probed, cache_dir: &Path) -> Vec<ExtractedImage> {
    let pictures = &probed.result.pictures;
    match item.media_type {
        Some(MediaType::Audio) => audio_cover::audio_cover(item, &probed.info, pictures, cache_dir)
            .into_iter()
            .collect(),
        Some(MediaType::Video) => {
            video_images::video_images(item, &probed.result.streams, pictures, cache_dir)
        }
        _ => Vec::new(),
    }
}

/// Writes the pictures on a blocking thread.
async fn save_images(images: Vec<Extracted<ExtractedImage>>) -> Vec<Extracted<ItemImage>> {
    let saved = tokio::task::spawn_blocking(move || {
        let mut saved = Vec::new();
        for extracted in images {
            if let Some(image) = extracted.image.save() {
                saved.push(Extracted {
                    index: extracted.index,
                    image,
                });
            }
        }
        saved
    })
    .await;
    saved.unwrap_or_default()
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
        file.peak_bitrate = previous.peak_bitrate;
        file.has_subtitles = previous.has_subtitles;
        file.timestamp = previous.timestamp;
    }
}

async fn run_probes(
    jobs: Vec<ProbeJob>,
    parallelism: usize,
    hook: Option<&ProbeHook>,
) -> Vec<(usize, Probed)> {
    let semaphore = Arc::new(Semaphore::new(parallelism.max(1)));
    let mut tasks = JoinSet::new();
    for job in jobs {
        let semaphore = Arc::clone(&semaphore);
        let hook = hook.cloned();
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let index = job.index;
            let probed = tokio::task::spawn_blocking(move || probe(&job, hook.as_ref())).await;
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

fn probe(job: &ProbeJob, hook: Option<&ProbeHook>) -> Option<Probed> {
    let path = job.path.as_path();
    match jf_probe::probe_file(path) {
        Ok(result) => {
            if let Some(hook) = hook {
                hook.run(&ProbedMedia {
                    item: job.item,
                    path,
                    result: &result,
                });
            }
            let file = ProbedFile {
                item: job.media,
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
        file.peak_bitrate = probed
            .result
            .peak_bitrate
            .map(|peak| i32::try_from(peak).unwrap_or(i32::MAX));
        let video = info
            .streams
            .iter()
            .find(|stream| stream.kind == MediaStreamType::Video);
        file.width = video.and_then(|stream| stream.video.width);
        file.height = video.and_then(|stream| stream.video.height);
        file.has_subtitles = info
            .streams
            .iter()
            .any(|stream| stream.kind == MediaStreamType::Subtitle);
        file.timestamp = info.timestamp;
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
