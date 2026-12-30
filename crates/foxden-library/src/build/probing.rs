//! `probe_media`: media facts (run time, container, bit rate, picture
//! size) and, for tracks, embedded tags on a scan.
//!
//! A file whose size and write time match the stored item's is not read
//! again: its stored facts are kept (its tags already reached the stored
//! metadata). New and changed files are probed with foxden-probe on blocking
//! threads, within the scan's `IoPermits`. Tags of a new track replace the
//! folder-based values (Jellyfin's refresh of a new item); a changed
//! track's tags merge as a scan does; a locked track's are not read
//! (`AudioFileProber`). Files foxden-probe does not read
//! natively (`ProbeError::Unsupported`) are probed by the server's ffprobe
//! (`FallbackProbe`, ADR 0009), and keep no media facts without one.
//! A probe that fails (an error, a transient one on a network share
//! included, or a panic) records nothing about the file: it keeps the
//! stored item's size, write time and sidecar set (none for a new item),
//! so the next scan probes it again.
//! A video's sidecar subtitle and audio files are found and probed with it
//! (`Sidecars`, numbered before the file's own streams); another sidecar
//! set probes an unchanged video again. A track's first lyrics file is its
//! lyrics stream; a track without one has the lyrics of its tags written
//! to `<name>.lrc` in its metadata folder (Jellyfin may write beside the
//! track; media folders stay read-only here, ADR 0023). Pictures embedded in a probed
//! file become its images (`audio_cover`, `video_images`) where the
//! library runs the fetcher for them (`ImageFetchers`; a file probed with
//! it off keeps the images it had), and the probe hook runs on each file
//! probed natively (`ProbeHook`: the server's subtitle extraction, ADR
//! 0021, which reads only such files).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::FileData;
use foxden_core::ImageSource;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MediaInfo;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::ServerPaths;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_os::background;
use foxden_probe::ProbeError;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use tokio::task::JoinSet;

use crate::build::AUDIO_IMAGE_EXTRACTOR;
use crate::build::EMBEDDED_IMAGE_EXTRACTOR;
use crate::build::ScannedItem;
use crate::build::audio_cover;
use crate::build::extracted_image::ExtractedImage;
use crate::build::fallback_probe::FallbackProbe;
use crate::build::pending_pictures::PendingPictures;
use crate::build::probe_hook::ProbeHook;
use crate::build::probe_hook::ProbedMedia;
use crate::build::probe_options::ProbeOptions;
use crate::build::sidecar_folders;
use crate::build::sidecar_streams;
use crate::build::sidecar_streams::Sidecars;
use crate::build::video_images;
use crate::metadata;
use crate::metadata::AtlTrack;
use crate::metadata::Refresh;
use crate::metadata::TaggedVideo;

/// The most keyframes stored for a file (about an hour of all-intra
/// video at 24 frames a second); more give none, and HLS falls back to
/// equal segments, which a stream of keyframes cuts exactly anyway.
const KEYFRAME_LIMIT: usize = 100_000;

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
    let sidecars =
        sidecar_folders::find_sidecars(items, options.metadata_dir, options.walked).await;
    let plan = plan_probes(items, stored, sidecars, options);
    let mut jobs = plan.probes;
    let mut started: Vec<usize> = jobs.iter().map(|job| job.index).collect();
    if !plan.sidecars_only.is_empty() {
        started.extend(plan.sidecars_only.iter().map(|job| job.index));
        jobs.extend(renumber_sidecars(items, plan.sidecars_only, options).await);
    }
    let mut probes = start_probes(jobs, options);
    // Pictures wait to be written in batches; each result is applied as
    // its probe ends, so the scan never holds every file's pictures.
    let mut pictures = PendingPictures::default();
    while let Some(joined) = probes.join_next().await {
        let Ok(Some((index, found))) = joined else {
            continue;
        };
        let scanned = &mut items[index];
        let item = &mut scanned.item;
        let is_new = !stored.contains_key(&item.id);
        let locked = item.is_locked || stored.get(&item.id).is_some_and(|known| known.is_locked);
        apply_probe(item, &found, is_new, locked, options);
        if locked {
            // `AudioFileProber` reads no tags into a locked track: its
            // ReplayGain stays as stored too.
            keep_tag_gain(item, stored.get(&item.id));
        }
        // A version keeps its name, the ending of its file's (ADR 0080).
        if item.media_type == Some(MediaType::Video) && !item.is_version() {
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
        if extracts_pictures(item, locked, options) {
            // A reprobed file's pictures replace those carried over.
            item.images
                .retain(|image| image.source != ImageSource::Embedded);
            for image in embedded_images(item, &found, options.cache_dir) {
                pictures.push(index, image);
            }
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
        if pictures.is_full() {
            pictures.save_into(items).await;
        }
    }
    pictures.save_into(items).await;
    forget_failed(items, &started, stored);
}

/// Puts back what the stored item says about the file (size, write time
/// and sidecar set, the probe's facts and a track's ReplayGain) for each
/// item of `started` that got no media (its probe failed or its task
/// panicked), or clears the size, write time and sidecar set of a new
/// item, so the next scan probes it again. Without the facts, a file
/// probed again on a refresh would keep none: the next scans find it
/// unchanged and keep what was saved.
fn forget_failed(items: &mut [ScannedItem], started: &[usize], stored: &HashMap<ItemId, Item>) {
    for &index in started {
        let scanned = &mut items[index];
        if scanned.media.is_some() {
            continue;
        }
        let item = &mut scanned.item;
        let known = stored.get(&item.id);
        match known.and_then(|stored| stored.file.as_ref()) {
            Some(previous) => {
                keep_facts(item, previous);
                if let Some(file) = &mut item.file {
                    file.size = previous.size;
                    file.file_modified = previous.file_modified;
                }
                keep_tag_gain(item, known);
            }
            None => {
                if let Some(file) = &mut item.file {
                    file.size = None;
                    file.file_modified = None;
                    file.sidecar_files = Vec::new();
                }
            }
        }
    }
}

/// What a scan probes.
struct ProbePlan {
    /// Files probed whole.
    probes: Vec<ProbeJob>,
    /// Unchanged videos whose sidecars changed: only the sidecars are
    /// probed.
    sidecars_only: Vec<ProbeJob>,
}

/// The files to probe: new and changed ones (`ProbeProvider.HasChanged`);
/// unchanged ones keep their stored facts, and an unchanged video with
/// other sidecars (a subtitle downloaded beside it) has only those probed
/// when the stored streams can be read.
fn plan_probes(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    mut sidecars: HashMap<usize, Sidecars>,
    options: &ProbeOptions<'_>,
) -> ProbePlan {
    let refresh = options.refresh;
    let mut jobs = Vec::new();
    let mut sidecars_only = Vec::new();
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
            Some(previous)
                if unchanged(previous, item.file.as_ref())
                    && media == ProbedItem::Video
                    && options.database.is_some() =>
            {
                keep_facts(item, previous);
                if let Some(file) = &mut item.file {
                    file.sidecar_files = paths;
                }
                if let Some(path) = &item.path {
                    sidecars_only.push(ProbeJob {
                        index,
                        item: item.id,
                        path: PathBuf::from(path),
                        media,
                        sidecars: found,
                        lyrics_target: None,
                        embedded_subtitles: options.embedded_subtitles,
                    });
                }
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
    ProbePlan {
        probes: jobs,
        sidecars_only,
    }
}

/// Probes the sidecars of unchanged videos whose sidecars changed, and
/// numbers their streams before the stored streams of the file, which is
/// not read again (as a probe of the whole file numbers them,
/// `sidecar_streams::numbered`). The videos whose stored streams cannot
/// be numbered so, or not read, are returned to be probed whole.
async fn renumber_sidecars(
    items: &mut [ScannedItem],
    jobs: Vec<ProbeJob>,
    options: &ProbeOptions<'_>,
) -> Vec<ProbeJob> {
    let Some(database) = options.database else {
        return jobs;
    };
    let ids: Vec<ItemId> = jobs.iter().map(|job| job.item).collect();
    let mut stored = match database.items().media_of(&ids).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::warn!(%error, "cannot read stored streams; probing the videos again");
            return jobs;
        }
    };
    let all_embedded_kept = options.embedded_subtitles == EmbeddedSubtitleOptions::AllowAll;
    let mut whole = Vec::new();
    let mut tasks = JoinSet::new();
    for job in jobs {
        let Some(media) = stored
            .remove(&job.item)
            .filter(|media| !media.streams.is_empty())
        else {
            whole.push(job);
            continue;
        };
        let permits = options.permits.clone();
        tasks.spawn(async move {
            let _permit = permits.acquire().await;
            let sidecars = job.sidecars.clone();
            let external = background::spawn_blocking(move || sidecars.streams()).await;
            (job, media, external.ok())
        });
    }
    while let Some(joined) = tasks.join_next().await {
        let Ok((job, media, external)) = joined else {
            continue;
        };
        let renumbered =
            external.and_then(|external| renumbered(media, external, all_embedded_kept));
        let Some(media) = renumbered else {
            whole.push(job);
            continue;
        };
        let scanned = &mut items[job.index];
        if let Some(file) = &mut scanned.item.file {
            file.has_subtitles = media
                .streams
                .iter()
                .any(|stream| stream.kind == MediaStreamType::Subtitle);
        }
        scanned.media = Some(media);
    }
    whole
}

/// The stored `media` of an unchanged video with its sidecars' streams
/// `external` (numbered from 0) before its own, numbered as a probe of
/// the whole file would: by position after the sidecars, or by the probe
/// without any. None when the stored numbers do not tell those: the own
/// streams kept the probe's numbers (no sidecars before) and some may
/// have been left out (`all_embedded_kept` false), or no sidecar stream
/// is left.
fn renumbered(
    mut media: ItemMedia,
    external: Vec<MediaStream>,
    all_embedded_kept: bool,
) -> Option<ItemMedia> {
    let (before, own): (Vec<MediaStream>, Vec<MediaStream>) = media
        .streams
        .into_iter()
        .partition(|stream| stream.is_external);
    let old_start = sidecar_streams::next_index(&before);
    let new_start = sidecar_streams::next_index(&external);
    media.streams = match (old_start, new_start) {
        (0, 0) => own,
        // The probe's numbers, the file's streams in their order.
        (0, _) if all_embedded_kept => sidecar_streams::numbered(external, own),
        (0, _) | (_, 0) => return None,
        _ => {
            // Positions after the sidecars, gaps of left-out subtitles kept.
            let mut streams = external;
            for mut stream in own {
                stream.index = stream.index - old_start + new_start;
                streams.push(stream);
            }
            streams
        }
    };
    Some(media)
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

/// Whether the library runs the fetcher for the pictures embedded in the
/// item's file (`Embedded Image Extractor` for a video, `Image Extractor`
/// for a track). A locked item runs none but on a full image refresh,
/// as Jellyfin's `CanRefreshImages` (the pictures it has stay).
fn extracts_pictures(item: &Item, locked: bool, options: &ProbeOptions<'_>) -> bool {
    let fetcher = match item.media_type {
        Some(MediaType::Audio) => AUDIO_IMAGE_EXTRACTOR,
        Some(MediaType::Video) => EMBEDDED_IMAGE_EXTRACTOR,
        _ => return false,
    };
    if locked
        && !options
            .refresh
            .is_some_and(|refresh| refresh.refreshes_images_fully(item.id))
    {
        return false;
    }
    options
        .image_fetchers
        .is_enabled(item.kind.as_str(), fetcher)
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

/// The probes of `jobs`, running (each holds an I/O permit while it
/// reads); each ends with its item's index and what it found.
fn start_probes(
    jobs: Vec<ProbeJob>,
    options: &ProbeOptions<'_>,
) -> JoinSet<Option<(usize, Probed)>> {
    let mut tasks = JoinSet::new();
    for job in jobs {
        let permits = options.permits.clone();
        let hook = options.hook.cloned();
        let fallback = options.fallback.cloned();
        tasks.spawn(async move {
            let _permit = permits.acquire().await;
            let index = job.index;
            let probed =
                background::spawn_blocking(move || probe(&job, hook.as_ref(), fallback.as_ref()))
                    .await;
            probed.ok().flatten().map(|probed| (index, probed))
        });
    }
    tasks
}

/// The probe of `job`'s file: native, and the hook run on it; else, for
/// a file foxden-probe does not read, the fallback's (without the hook:
/// what it does reads the file natively again). Failures are logged.
fn read_probe(
    job: &ProbeJob,
    hook: Option<&ProbeHook>,
    fallback: Option<&FallbackProbe>,
) -> Option<ProbeResult> {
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
            Some(result)
        }
        Err(error @ ProbeError::Unsupported(_)) => {
            let Some(fallback) = fallback else {
                tracing::warn!(
                    file = %path.display(),
                    %error,
                    "cannot probe media file, and no ffprobe was found to fall back on"
                );
                return None;
            };
            match fallback.probe(path) {
                Ok(result) => {
                    tracing::debug!(file = %path.display(), %error, "media file probed by ffprobe");
                    Some(result)
                }
                Err(fallback_error) => {
                    tracing::warn!(
                        file = %path.display(),
                        native = %error,
                        ffprobe = %fallback_error,
                        "cannot probe media file, natively or with ffprobe"
                    );
                    None
                }
            }
        }
        Err(error) => {
            tracing::warn!(file = %path.display(), %error, "cannot probe media file");
            None
        }
    }
}

fn probe(
    job: &ProbeJob,
    hook: Option<&ProbeHook>,
    fallback: Option<&FallbackProbe>,
) -> Option<Probed> {
    let path = job.path.as_path();
    let mut result = read_probe(job, hook, fallback)?;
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
        // Results wait for the scan's others: keep the one
        // picture the cover comes from, and not the raw tags.
        result.raw_tags = foxden_probe::RawTags::default();
        let cover = audio_cover::chosen_stream(&info);
        result
            .pictures
            .retain(|picture| Some(picture.stream_index) == cover);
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

/// Writes what the probe found into `item`: the file's facts, and for a
/// track that is not `locked` its tags (`AudioFileProber` reads none into
/// a locked item, so its edits stay).
fn apply_probe(
    item: &mut Item,
    probed: &Probed,
    is_new: bool,
    locked: bool,
    options: &ProbeOptions<'_>,
) {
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
        && !locked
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
