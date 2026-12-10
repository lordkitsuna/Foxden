//! `probe_media`: media facts (run time, container, bit rate, picture
//! size) and, for tracks, embedded tags on a scan.
//!
//! A file whose size and write time match the stored item's is not read
//! again: its stored facts are kept (its tags already reached the stored
//! metadata). New and changed files are probed with jf-probe on blocking
//! threads, within the scan's `IoPermits`. Tags of a new track replace the
//! folder-based values (Jellyfin's refresh of a new item); a changed
//! track's tags merge as a scan does. Files jf-probe cannot read natively
//! keep no media facts until the ffprobe fallback exists (ADR 0009).
//! A video's sidecar subtitle and audio files are found and probed with it
//! (`Sidecars`, numbered before the file's own streams); another sidecar
//! set probes an unchanged video again. Pictures embedded in a probed
//! file become its images
//! (`audio_cover`, `video_images`), and the probe hook runs on each probed
//! file (`ProbeHook`: the server's subtitle extraction, ADR 0021).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use jf_core::FileData;
use jf_core::ImageSource;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemImage;
use jf_core::MediaInfo;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_core::ServerPaths;
use jf_db::ItemKeyframes;
use jf_db::ItemMedia;
use jf_probe::ProbeResult;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use tokio::task::JoinSet;

use crate::IoPermits;
use crate::build::ChapterSettings;
use crate::build::RefreshTargets;
use crate::build::ScannedItem;
use crate::build::audio_cover;
use crate::build::extracted_image::ExtractedImage;
use crate::build::probe_hook::ProbeHook;
use crate::build::probe_hook::ProbedMedia;
use crate::build::sidecar_streams;
use crate::build::sidecar_streams::Sidecars;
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
    /// The scan's budget of file operations.
    pub permits: &'a IoPermits,
    /// From the library options.
    pub tag_options: AudioTagOptions,
    pub person_ids: PersonIds<'a>,
    /// Run on each probed file.
    pub hook: Option<&'a ProbeHook>,
    /// Jellyfin's `InternalMetadataPath`, where an item's downloaded and
    /// uploaded subtitles are looked for too.
    pub metadata_dir: &'a Path,
    /// A metadata refresh's items and options: those it reprobes are
    /// probed even when unchanged (none for a plain scan).
    pub refresh: Option<&'a RefreshTargets>,
    /// Dummy chapters and chapter names.
    pub chapters: &'a ChapterSettings,
}

/// A file to probe.
struct ProbeJob {
    /// Its item's position in the scan.
    index: usize,
    item: ItemId,
    path: PathBuf,
    media: ProbedItem,
    /// A video's sidecar files, probed with it.
    sidecars: Sidecars,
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
    let sidecars = find_sidecars(items, options.metadata_dir).await;
    let jobs = plan_probes(items, stored, sidecars, options.refresh);
    let probed = run_probes(jobs, options.permits, options.hook).await;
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
        let mut chapters = info.chapters;
        if item.media_type == Some(MediaType::Video) {
            options
                .chapters
                .complete(&mut chapters, &info.streams, info.run_time_ticks);
        }
        scanned.media = Some(ItemMedia {
            item: item.id,
            streams: info.streams,
            chapters,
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

/// The files to probe: new and changed ones (`ProbeProvider.HasChanged`);
/// unchanged ones keep their stored facts.
fn plan_probes(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    mut sidecars: HashMap<usize, Sidecars>,
    refresh: Option<&RefreshTargets>,
) -> Vec<ProbeJob> {
    let mut jobs = Vec::new();
    for (index, scanned) in items.iter_mut().enumerate() {
        let stored_file = stored
            .get(&scanned.item.id)
            .and_then(|item| item.file.as_ref());
        let written = |file: Option<&FileData>| file.and_then(|file| file.file_modified);
        // Only videos have extracted data; a missing time is no change.
        scanned.file_changed = probed_item(&scanned.item) == Some(ProbedItem::Video)
            && matches!(
                (written(scanned.item.file.as_ref()), written(stored_file)),
                (Some(now), Some(then)) if now != then
            );
        let item = &mut scanned.item;
        let Some(media) = probed_item(item) else {
            continue;
        };
        let found = sidecars.remove(&index).unwrap_or_default();
        let paths = found.paths();
        let previous = stored
            .get(&item.id)
            .and_then(|stored| stored.file.as_ref())
            .filter(|_| !refresh.is_some_and(|refresh| refresh.reprobes(item.id)));
        match previous {
            // `ProbeProvider.HasChanged`: the file, or its sidecar set.
            Some(previous)
                if unchanged(previous, item.file.as_ref()) && previous.sidecar_files == paths =>
            {
                keep_facts(item, previous);
            }
            _ => {
                if let Some(file) = &mut item.file {
                    // Recorded as matched, so a sidecar that does not probe
                    // does not make every scan probe again.
                    file.sidecar_files = paths;
                }
                if let Some(path) = &item.path {
                    jobs.push(ProbeJob {
                        index,
                        item: item.id,
                        path: PathBuf::from(path),
                        media,
                        sidecars: found,
                    });
                }
            }
        }
    }
    jobs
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
        file.sidecar_files.clone_from(&previous.sidecar_files);
    }
}

/// Where to look for one video's sidecars.
struct VideoFolders {
    /// The video's position in the scan.
    index: usize,
    path: String,
    folder: PathBuf,
    metadata: PathBuf,
    /// Sidecars left out (ADR 0023).
    hidden: Vec<String>,
}

/// The sidecars of the scan's videos, by position in `items`: their
/// folders and internal metadata folders listed once each, on a blocking
/// thread.
async fn find_sidecars(items: &[ScannedItem], metadata_dir: &Path) -> HashMap<usize, Sidecars> {
    let mut videos = Vec::new();
    for (index, scanned) in items.iter().enumerate() {
        let item = &scanned.item;
        if item.media_type != Some(MediaType::Video) {
            continue;
        }
        let Some(path) = item.path.clone() else {
            continue;
        };
        let Some(folder) = Path::new(&path).parent().map(Path::to_path_buf) else {
            continue;
        };
        let metadata = ServerPaths::item_metadata_dir(metadata_dir, item.id);
        let hidden = item
            .file
            .as_ref()
            .map(|file| file.hidden_sidecars.clone())
            .unwrap_or_default();
        videos.push(VideoFolders {
            index,
            path,
            folder,
            metadata,
            hidden,
        });
    }
    let found = tokio::task::spawn_blocking(move || {
        let mut folders = Vec::new();
        for video in &videos {
            folders.push(video.folder.clone());
            folders.push(video.metadata.clone());
        }
        let listings = sidecar_streams::list_folders(folders);
        let mut found = HashMap::new();
        for video in videos {
            let mut candidates = listings.get(&video.folder).cloned().unwrap_or_default();
            candidates.extend(listings.get(&video.metadata).cloned().unwrap_or_default());
            // Sidecars an administrator deleted stay out (ADR 0023).
            candidates.retain(|candidate| !video.hidden.contains(candidate));
            let (index, path) = (video.index, video.path);
            let sidecars = Sidecars::find(&path, &candidates);
            if sidecars != Sidecars::default() {
                found.insert(index, sidecars);
            }
        }
        found
    })
    .await;
    found.unwrap_or_default()
}

async fn run_probes(
    jobs: Vec<ProbeJob>,
    permits: &IoPermits,
    hook: Option<&ProbeHook>,
) -> Vec<(usize, Probed)> {
    let mut tasks = JoinSet::new();
    for job in jobs {
        let permits = permits.clone();
        let hook = hook.cloned();
        tasks.spawn(async move {
            let _permit = permits.acquire().await;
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
            let mut info = jf_probe::media_info(&result, &file);
            if job.sidecars != Sidecars::default() {
                let own = std::mem::take(&mut info.streams);
                info.streams = sidecar_streams::numbered(job.sidecars.streams(), own);
            }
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
