//! `probe_media`: media facts (run time, container, bit rate, picture
//! size) and, for tracks, embedded tags on a scan.
//!
//! A file whose size and write time match the stored item's is not read
//! again: its stored facts are kept (its tags already reached the stored
//! metadata). New and changed files are probed with foxden-probe on blocking
//! threads, within the scan's `IoPermits`. Tags of a new track replace the
//! folder-based values (Jellyfin's refresh of a new item); a changed
//! track's tags merge as a scan does. Files foxden-probe cannot read natively
//! keep no media facts until the ffprobe fallback exists (ADR 0009).
//! A video's sidecar subtitle and audio files are found and probed with it
//! (`Sidecars`, numbered before the file's own streams); another sidecar
//! set probes an unchanged video again. A track's first lyrics file is its
//! lyrics stream; a track without one has the lyrics of its tags written
//! to `<name>.lrc` in its metadata folder (Jellyfin may write beside the
//! track; media folders stay read-only here, ADR 0023). Pictures embedded in a probed
//! file become its images
//! (`audio_cover`, `video_images`), and the probe hook runs on each probed
//! file (`ProbeHook`: the server's subtitle extraction, ADR 0021).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::FileData;
use foxden_core::ImageSource;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::MediaInfo;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::ServerPaths;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_os::background;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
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
use crate::metadata::AtlTrack;
use crate::metadata::AudioTagOptions;
use crate::metadata::EmbeddedVideoOptions;
use crate::metadata::PersonIds;
use crate::metadata::Refresh;
use crate::metadata::TaggedVideo;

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
    /// The library's `AllowEmbeddedSubtitles`: which of a video's own
    /// subtitle streams are kept (sidecars always are).
    pub embedded_subtitles: EmbeddedSubtitleOptions,
    /// The library's switches for a video's embedded title and numbers.
    pub embedded_video: EmbeddedVideoOptions,
}

/// A file to probe.
struct ProbeJob {
    /// Its item's position in the scan.
    index: usize,
    item: ItemId,
    path: PathBuf,
    media: ProbedItem,
    /// A video's sidecar files, probed with it, or a track's lyrics files.
    sidecars: Sidecars,
    /// Where a track without lyrics files saves the lyrics of its tags.
    lyrics_target: Option<PathBuf>,
    embedded_subtitles: EmbeddedSubtitleOptions,
}

/// What a probe found.
struct Probed {
    info: MediaInfo,
    result: ProbeResult,
    /// A track's tags.
    track: Option<AtlTrack>,
    /// The lyrics file written from the track's tags.
    saved_lyrics: Option<String>,
}

/// Probes the new and changed media files of `items`; `stored` holds the
/// items already in the database, by id.
pub async fn probe_media(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    options: &ProbeOptions<'_>,
) {
    let sidecars = find_sidecars(items, options.metadata_dir).await;
    let jobs = plan_probes(items, stored, sidecars, options);
    let probed = run_probes(jobs, options.permits, options.hook).await;
    let mut extracted = Vec::new();
    for (index, found) in probed {
        let scanned = &mut items[index];
        let item = &mut scanned.item;
        let is_new = !stored.contains_key(&item.id);
        apply_probe(item, &found, is_new, options);
        if item.media_type == Some(MediaType::Video) {
            let video = TaggedVideo {
                kind: item.kind,
                is_extra: item.extra_type.is_some(),
                has_nfo: scanned.nfo.is_some(),
                container: found.info.container.as_deref(),
            };
            let mut merged = metadata::item_metadata(item);
            metadata::apply_video_tags(
                &mut merged,
                &found.info.metadata,
                video,
                options.embedded_video,
            );
            metadata::set_item_metadata(item, &merged, &options.person_ids);
        }
        if let (Some(file), Some(saved)) = (&mut item.file, &found.saved_lyrics) {
            // Recorded as matched: the next scan finds it unchanged.
            file.sidecar_files.push(saved.clone());
        }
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
    options: &ProbeOptions<'_>,
) -> Vec<ProbeJob> {
    let refresh = options.refresh;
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
                keep_tag_gain(item, stored.get(&item.id));
            }
            _ => {
                if let Some(file) = &mut item.file {
                    // Recorded as matched, so a sidecar that does not probe
                    // does not make every scan probe again.
                    file.sidecar_files = paths;
                }
                if let Some(path) = &item.path {
                    let lyrics_target = if found.lyrics.is_empty() {
                        lyrics_target(item, path, options)
                    } else {
                        None
                    };
                    jobs.push(ProbeJob {
                        index,
                        item: item.id,
                        path: PathBuf::from(path),
                        media,
                        sidecars: found,
                        lyrics_target,
                        embedded_subtitles: options.embedded_subtitles,
                    });
                }
            }
        }
    }
    jobs
}

/// Where the lyrics of a track's tags are saved: `<track name>.lrc` in its
/// internal metadata folder, whatever `SaveLyricsWithMedia` says (media
/// folders stay read-only, ADR 0023); none for a locked item, an extra,
/// not a track, or lyrics deleted through the API (hidden, so the tags do
/// not bring them back).
fn lyrics_target(item: &Item, track: &str, options: &ProbeOptions<'_>) -> Option<PathBuf> {
    if item.media_type != Some(MediaType::Audio) || item.is_locked || item.extra_type.is_some() {
        return None;
    }
    let name = format!("{}.lrc", Path::new(track).file_stem()?.to_string_lossy());
    let target = ServerPaths::item_metadata_dir(options.metadata_dir, item.id).join(name);
    let hidden = item.file.as_ref().is_some_and(|file| {
        file.hidden_sidecars
            .iter()
            .any(|path| Path::new(path) == target)
    });
    (!hidden).then_some(target)
}

/// Writes `lyrics` to `path`; the path written. Blocking.
fn save_lyrics(path: &Path, lyrics: &str) -> Option<String> {
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, lyrics));
    match written {
        Ok(()) => Some(path.to_string_lossy().into_owned()),
        Err(error) => {
            tracing::warn!(file = %path.display(), %error, "cannot save a track's lyrics");
            None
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
    let saved = background::spawn_blocking(move || {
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

/// Keeps the ReplayGain the tags of an unchanged track gave.
fn keep_tag_gain(item: &mut Item, stored: Option<&Item>) {
    let gain = stored
        .and_then(|stored| stored.audio.as_ref())
        .and_then(|audio| audio.normalization_gain);
    if let Some(audio) = &mut item.audio {
        audio.normalization_gain = gain;
    }
}

/// Where to look for one video's or track's sidecars.
struct SidecarFolders {
    /// The file's position in the scan.
    index: usize,
    media: MediaType,
    path: String,
    folder: PathBuf,
    metadata: PathBuf,
    /// Sidecars left out (ADR 0023).
    hidden: Vec<String>,
}

/// The sidecars of the scan's videos and tracks, by position in `items`:
/// their folders and internal metadata folders listed once each, on a
/// blocking thread.
async fn find_sidecars(items: &[ScannedItem], metadata_dir: &Path) -> HashMap<usize, Sidecars> {
    let mut videos = Vec::new();
    for (index, scanned) in items.iter().enumerate() {
        let item = &scanned.item;
        let Some(media @ (MediaType::Video | MediaType::Audio)) = item.media_type else {
            continue;
        };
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
        videos.push(SidecarFolders {
            index,
            media,
            path,
            folder,
            metadata,
            hidden,
        });
    }
    let found = background::spawn_blocking(move || {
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
            let sidecars = if video.media == MediaType::Audio {
                Sidecars::find_lyrics(&path, &candidates)
            } else {
                Sidecars::find(&path, &candidates)
            };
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
            let probed = background::spawn_blocking(move || probe(&job, hook.as_ref())).await;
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
    match foxden_probe::probe_file(path) {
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
            let mut info = foxden_probe::media_info(&result, &file);
            let mut track = None;
            let mut saved_lyrics = None;
            if job.media == ProbedItem::Audio {
                let tags = metadata::atl_track(&result.raw_tags);
                let index = sidecar_streams::next_index(&info.streams);
                if let Some(stream) = job.sidecars.lyric_stream(index) {
                    info.streams.push(stream);
                } else if let Some(lyrics) = metadata::embedded_lyrics(&tags.lyrics)
                    && let Some(target) = &job.lyrics_target
                    && let Some(saved) = save_lyrics(target, &lyrics)
                {
                    info.streams
                        .push(sidecar_streams::lyric_stream(index, &saved, None));
                    saved_lyrics = Some(saved);
                }
                track = Some(tags);
            } else {
                if job.sidecars != Sidecars::default() {
                    let own = std::mem::take(&mut info.streams);
                    info.streams = sidecar_streams::numbered(job.sidecars.streams(), own);
                }
                // After numbering: the streams kept keep their indexes.
                info.streams
                    .retain(|stream| keeps_subtitle(stream, job.embedded_subtitles));
            }
            Some(Probed {
                info,
                result,
                track,
                saved_lyrics,
            })
        }
        Err(error) => {
            tracing::warn!(file = %path.display(), %error, "cannot probe media file");
            None
        }
    }
}

/// Whether `stream` stays under `allowed` (`AllowEmbeddedSubtitles`, as
/// `FFProbeVideoInfo` removes embedded text or picture subtitles); streams
/// other than embedded subtitles always do.
fn keeps_subtitle(stream: &MediaStream, allowed: EmbeddedSubtitleOptions) -> bool {
    if stream.kind != MediaStreamType::Subtitle || stream.is_external {
        return true;
    }
    match allowed {
        EmbeddedSubtitleOptions::AllowAll => true,
        EmbeddedSubtitleOptions::AllowText => stream.is_text_subtitle(),
        EmbeddedSubtitleOptions::AllowImage => !stream.is_text_subtitle(),
        EmbeddedSubtitleOptions::AllowNone => false,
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
    if item.media_type == Some(MediaType::Audio)
        && item.extra_type.is_none()
        && let Some(track) = &probed.track
    {
        let tags = metadata::read_audio_tags(track, &info.metadata, &options.tag_options);
        let mut merged = metadata::item_metadata(item);
        // `ReplaceAllMetadata` takes the tags' values over those kept
        // (the album the folder gave meanwhile included).
        let replacing = options
            .refresh
            .is_some_and(|refresh| refresh.replaces_metadata(item.id));
        let refresh = if is_new || replacing {
            Refresh::ReplaceAll
        } else {
            Refresh::Scan
        };
        metadata::apply_audio_tags(&mut merged, &tags, refresh);
        metadata::set_item_metadata(item, &merged, &options.person_ids);
        // `AudioFileProber`: the `REPLAYGAIN_TRACK_GAIN` tag.
        if let Some(audio) = &mut item.audio {
            audio.normalization_gain = tags.normalization_gain;
        }
    }
}
