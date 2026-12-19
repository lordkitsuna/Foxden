//! A video's trickplay sets brought up to date (Jellyfin's
//! `TrickplayManager.RefreshTrickplayDataAsync`): cleared when its library
//! turns them off or a refresh replaces them; each configured width
//! kept, imported from sheets already on disk, or made, all missing
//! widths in one pass (ADR 0062); folders without a set removed. One
//! video is made at a time.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::Library;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TrickplayInfo;
use foxden_core::TrickplayLocation;
use foxden_db::TrickplayVideo;
use foxden_images::ImageFacts;
use foxden_library::trickplay_placement;
use foxden_media::file_position;
#[cfg(feature = "gpu")]
use foxden_media::gpu_backend::GpuAvailability;
use foxden_media::sampler_backends::SamplerBackends;
use foxden_media::sampling_error::SamplingError;
use foxden_media::trickplay_generator;
use foxden_media::trickplay_generator::TrickplayRequest;
use foxden_media::trickplay_sheets::SheetLayout;
use foxden_model::generated::objects::TrickplayOptions;
use foxden_os::background;

use crate::AppState;
use crate::config::encoding_settings::EncodingSettings;

/// Ticks in a millisecond.
const TICKS_PER_MILLISECOND: i64 = 10_000;

/// The smallest interval Jellyfin accepts, in milliseconds.
const MIN_INTERVAL: i32 = 1000;

/// Why a video's sets were not brought up to date.
#[derive(Debug, thiserror::Error)]
pub enum TrickplayRefreshError {
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
    #[error(transparent)]
    Generate(#[from] SamplingError),
    #[error("cannot write the sheets: {0}")]
    Write(#[from] io::Error),
}

/// What a refresh does to sets already made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefreshMode {
    /// Keeps them; makes the missing ones.
    Missing,
    /// Makes them all again (`regenerateTrickplay`).
    Replace,
}

/// Brings `video`'s sets up to date as `mode` says.
///
/// # Errors
/// The database fails, or the sets cannot be made or written.
pub async fn refresh(
    state: &AppState,
    video: &TrickplayVideo,
    mode: RefreshMode,
) -> Result<(), TrickplayRefreshError> {
    let replace = mode == RefreshMode::Replace;
    let options = state.config.server().trickplay_options.clone();
    let interval = options.interval.max(MIN_INTERVAL);
    let Some(Eligible {
        library,
        stream,
        file_stream,
    }) = eligible(state, video, interval).await?
    else {
        return Ok(());
    };
    let media_path = Path::new(&video.path);
    let location = trickplay_placement::location(&library.options);
    let repository = state.database.trickplay();
    let _one_at_a_time = state.pictures.lock().await;
    // A set not yet moved to a new `TrickplayPath` is kept where it is
    // until the move reaches it (it takes the same lock).
    let directory = state
        .environment
        .paths
        .trickplay
        .found_folder(video.id, media_path, location);
    if !library.options.enable_trickplay_image_extraction || replace {
        remove_folder(&directory).await;
        repository.delete_item(video.id).await?;
        if !replace {
            return Ok(());
        }
    }
    if !tokio::fs::try_exists(media_path).await.unwrap_or(false) {
        tracing::warn!(path = %video.path, "Media not found for trickplay");
        return Ok(());
    }
    if is_backdrop(media_path) {
        return Ok(());
    }
    let video_width = stream
        .video
        .width
        .and_then(|width| u32::try_from(width).ok())
        .unwrap_or(0);
    let missing = missing_widths(state, video, &directory, &options, video_width, replace).await?;
    if !missing.is_empty() {
        let layout = layout(&options, interval);
        make(state, video, file_stream, &directory, missing, layout).await?;
    }
    prune(state, video, &directory).await?;
    Ok(())
}

/// The set widths to make: those without sheets (all of them when
/// replacing); sheets found without a set are imported.
async fn missing_widths(
    state: &AppState,
    video: &TrickplayVideo,
    directory: &Path,
    options: &TrickplayOptions,
    video_width: u32,
    replace: bool,
) -> Result<Vec<i32>, TrickplayRefreshError> {
    let interval = options.interval.max(MIN_INTERVAL);
    let repository = state.database.trickplay();
    let stored = repository.of_items(&[video.id]).await?;
    let mut missing: Vec<i32> = Vec::new();
    for &wanted in &options.width_resolutions {
        let width = trickplay_generator::set_width(wanted, video_width);
        let folder = directory.join(foxden_core::trickplay_folder_name(
            width,
            options.tile_width,
            options.tile_height,
        ));
        let sheets = sheet_files(&folder).await;
        if !replace && !sheets.is_empty() {
            if !stored.iter().any(|info| info.width == width) {
                let info = import(video, width, options, interval, &sheets).await;
                repository.save(&info).await?;
            }
            continue;
        }
        if !missing.contains(&width) {
            missing.push(width);
        }
    }
    Ok(missing)
}

/// What a video that can have trickplay has.
struct Eligible {
    library: Library,
    /// Its video stream.
    stream: MediaStream,
    /// That stream's position in the file (the stored numbering counts
    /// sidecar streams first).
    file_stream: usize,
}

/// The video's library and stream, when it can have trickplay
/// (`CanGenerateTrickplay`: a run time of at least one interval, a video
/// stream; in a library).
async fn eligible(
    state: &AppState,
    video: &TrickplayVideo,
    interval: i32,
) -> Result<Option<Eligible>, TrickplayRefreshError> {
    let long_enough = video
        .run_time_ticks
        .is_some_and(|ticks| ticks >= i64::from(interval) * TICKS_PER_MILLISECOND);
    let Some(library_id) = video.library_id.filter(|_| long_enough) else {
        return Ok(None);
    };
    let Some(library) = state.database.libraries().get(library_id).await? else {
        return Ok(None);
    };
    let media = state.database.items().media_of(&[video.id]).await?;
    let Some(streams) = media.get(&video.id).map(|media| media.streams.as_slice()) else {
        return Ok(None);
    };
    let Some(stream) = streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Video)
    else {
        return Ok(None);
    };
    let Some(file_stream) = file_position::file_position(streams, stream.index) else {
        return Ok(None);
    };
    Ok(Some(Eligible {
        library,
        stream: stream.clone(),
        file_stream,
    }))
}

/// Makes the sets of `widths` and stores them.
async fn make(
    state: &AppState,
    video: &TrickplayVideo,
    file_stream: usize,
    directory: &Path,
    widths: Vec<i32>,
    layout: SheetLayout,
) -> Result<(), TrickplayRefreshError> {
    let request = TrickplayRequest {
        path: PathBuf::from(&video.path),
        stream: file_stream,
        widths,
        layout,
    };
    tracing::info!(path = %video.path, widths = ?request.widths, "Creating trickplay files");
    let sets = trickplay_generator::generate(&request, &backends(state)).await?;
    let repository = state.database.trickplay();
    for set in sets {
        let info = set.sheets.info(video.id, set.width, set.size, layout);
        let folder = directory.join(info.folder_name());
        // The row first: a refresh stopped before the rename finds a set
        // without sheets and makes it again, never sheets without a set
        // (which it would import).
        let partial = write_partial(&folder, &set.sheets.sheets).await?;
        repository.save(&info).await?;
        remove_folder(&folder).await;
        tokio::fs::rename(&partial, &folder).await?;
    }
    tracing::info!(path = %video.path, "Finished creation of trickplay files");
    Ok(())
}

/// How pictures are made on this server.
pub(crate) fn backends(state: &AppState) -> SamplerBackends {
    let found = state.media.ffmpeg.as_ref();
    SamplerBackends {
        #[cfg(feature = "gpu")]
        gpu: matches!(state.media.gpu, GpuAvailability::Found(_))
            .then(|| std::sync::Arc::clone(&state.media.gpu_device)),
        ffmpeg: found.map(|found| found.ffmpeg.clone()),
        tonemapx: found.is_some_and(|found| found.tonemapx_supported),
        tone_mapping: EncodingSettings::read(&state.config)
            .transcode()
            .video
            .tone_mapping,
    }
}

/// The sheets' layout from the options (tile counts at least 1, JPEG
/// quality 1 to 100).
fn layout(options: &TrickplayOptions, interval: i32) -> SheetLayout {
    let count = |value: i32| u32::try_from(value.max(1)).unwrap_or(1);
    SheetLayout {
        interval,
        tile_width: count(options.tile_width),
        tile_height: count(options.tile_height),
        jpeg_quality: u8::try_from(options.jpeg_quality.clamp(1, 100)).unwrap_or(90),
    }
}

/// The set Jellyfin records for sheets found without one: a thumbnail
/// per file (as Jellyfin counts them), the tallest sheet over its rows,
/// the largest sheet's bandwidth (whole seconds); the folder's width
/// (Jellyfin records the configured one, which pruning would then take
/// the folder for).
async fn import(
    video: &TrickplayVideo,
    width: i32,
    options: &TrickplayOptions,
    interval: i32,
    sheets: &[PathBuf],
) -> TrickplayInfo {
    let tile_height = options.tile_height.max(1);
    let tile_width = options.tile_width.max(1);
    let seconds = u64::from((interval / 1000).max(1).unsigned_abs());
    let mut height = 0;
    let mut bandwidth = 0;
    for sheet in sheets {
        let path = sheet.clone();
        let facts = background::spawn_blocking(move || ImageFacts::read(&path))
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(facts) = facts {
            let rows = u64::from(facts.height).div_ceil(u64::from(tile_height.unsigned_abs()));
            height = height.max(i32::try_from(rows).unwrap_or(i32::MAX));
        }
        let bytes = tokio::fs::metadata(sheet)
            .await
            .map_or(0, |metadata| metadata.len());
        let bits = bytes.saturating_mul(8);
        let per =
            u64::from(tile_width.unsigned_abs()) * u64::from(tile_height.unsigned_abs()) * seconds;
        bandwidth = bandwidth.max(i32::try_from(bits.div_ceil(per)).unwrap_or(i32::MAX));
    }
    TrickplayInfo {
        item_id: video.id,
        width,
        height,
        tile_width,
        tile_height,
        thumbnail_count: i32::try_from(sheets.len()).unwrap_or(i32::MAX),
        interval,
        bandwidth,
    }
}

/// The files in a set's folder (none when it is missing).
async fn sheet_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(folder).await else {
        return files;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_type().await.is_ok_and(|kind| kind.is_file()) {
            files.push(entry.path());
        }
    }
    files
}

/// Writes `sheets` as `0.jpg`, `1.jpg`, ... into a folder beside
/// `folder` (`<folder>.partial`), to be renamed into place: its path.
async fn write_partial(folder: &Path, sheets: &[Vec<u8>]) -> io::Result<PathBuf> {
    let mut partial = folder.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    remove_folder(&partial).await;
    tokio::fs::create_dir_all(&partial).await?;
    for (index, sheet) in sheets.iter().enumerate() {
        tokio::fs::write(partial.join(format!("{index}.jpg")), sheet).await?;
    }
    Ok(partial)
}

/// Removes the folders of `directory` that hold no stored set.
async fn prune(
    state: &AppState,
    video: &TrickplayVideo,
    directory: &Path,
) -> Result<(), TrickplayRefreshError> {
    let Ok(mut entries) = tokio::fs::read_dir(directory).await else {
        return Ok(());
    };
    let stored = state.database.trickplay().of_items(&[video.id]).await?;
    let expected: HashSet<String> = stored.iter().map(TrickplayInfo::folder_name).collect();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let is_folder = entry.file_type().await.is_ok_and(|kind| kind.is_dir());
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_folder && !expected.contains(&name) {
            tracing::warn!(path = %video.path, folder = %name, "Pruning trickplay files");
            remove_folder(&entry.path()).await;
        }
    }
    Ok(())
}

/// Removes `folder` and what it holds, if it exists.
async fn remove_folder(folder: &Path) {
    match tokio::fs::remove_dir_all(folder).await {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(folder = %folder.display(), %error, "Unable to clear trickplay directory");
        }
    }
}

/// Moves `video`'s sets (`sets`) to where its library keeps them now
/// (`MoveGeneratedTrickplayDataAsync`): each set whose folder in the other
/// place holds files replaces the one in the right place; the other
/// place's item folder goes when no set folder is left in it. A set
/// beside the media that is not the server's (`trickplay_placement`) is
/// copied instead, once, and left where it is.
///
/// # Errors
/// The database fails, or a set cannot be moved.
pub async fn move_sets(
    state: &AppState,
    video: &TrickplayVideo,
    sets: &[TrickplayInfo],
) -> Result<(), TrickplayRefreshError> {
    let interval = state
        .config
        .server()
        .trickplay_options
        .interval
        .max(MIN_INTERVAL);
    let Some(Eligible { library, .. }) = eligible(state, video, interval).await? else {
        return Ok(());
    };
    if !library.options.enable_trickplay_image_extraction {
        return Ok(());
    }
    let _one_at_a_time = state.pictures.lock().await;
    let (from, to, source) = match trickplay_placement::location(&library.options) {
        TrickplayLocation::WithMedia => (
            TrickplayLocation::DataFolder,
            TrickplayLocation::WithMedia,
            Source::Take,
        ),
        TrickplayLocation::DataFolder => (
            TrickplayLocation::WithMedia,
            TrickplayLocation::DataFolder,
            Source::Leave,
        ),
    };
    let store = &state.environment.paths.trickplay;
    let media = Path::new(&video.path);
    let origin = store.found_folder(video.id, media, from);
    let target = store.found_folder(video.id, media, to);
    let mut moved_any = false;
    for set in sets {
        let folder = set.folder_name();
        let moving = origin.join(&folder);
        if sheet_files(&moving).await.is_empty() {
            continue;
        }
        let destination = target.join(&folder);
        if source == Source::Leave && !sheet_files(&destination).await.is_empty() {
            continue;
        }
        move_folder(&moving, &destination, source).await?;
        moved_any = true;
        tracing::info!(path = %video.path, to = %target.display(), "Moved trickplay images");
    }
    if source == Source::Take && moved_any && no_folders_in(&origin).await {
        // As Jellyfin: only an empty folder goes (files in it keep it).
        let _ = tokio::fs::remove_dir(&origin).await;
    }
    Ok(())
}

/// What a move does with the folder it moves from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The server's: it goes.
    Take,
    /// Beside the media and not the server's: it stays as it is.
    Leave,
}

/// Moves `from` to `to`, replacing it; across file systems by copying
/// (`ManagedFileSystem.MoveDirectory`), and always by copying when
/// `source` is left. The set reaches `<to>.partial` first, so a failed
/// move leaves `to` as it was.
async fn move_folder(from: &Path, to: &Path, source: Source) -> io::Result<()> {
    let mut staging = to.as_os_str().to_owned();
    staging.push(".partial");
    let staging = PathBuf::from(staging);
    if let Some(parent) = to.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    remove_folder(&staging).await;
    let copied = source == Source::Leave || tokio::fs::rename(from, &staging).await.is_err();
    if copied {
        tokio::fs::create_dir_all(&staging).await?;
        let mut entries = tokio::fs::read_dir(from).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await?.is_file() {
                tokio::fs::copy(entry.path(), staging.join(entry.file_name())).await?;
            }
        }
    }
    remove_folder(to).await;
    tokio::fs::rename(&staging, to).await?;
    if copied && source == Source::Take {
        tokio::fs::remove_dir_all(from).await?;
    }
    Ok(())
}

/// Whether `folder` exists and holds no folders.
async fn no_folders_in(folder: &Path) -> bool {
    let Ok(mut entries) = tokio::fs::read_dir(folder).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_type().await.is_ok_and(|kind| kind.is_dir()) {
            return false;
        }
    }
    true
}

/// Whether the video is a backdrop (in a `backdrops` folder), which gets
/// no trickplay.
fn is_backdrop(media_path: &Path) -> bool {
    media_path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name.eq_ignore_ascii_case("backdrops"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrops_are_left_out() {
        assert!(is_backdrop(Path::new("/m/Film/Backdrops/clip.mkv")));
        assert!(!is_backdrop(Path::new("/m/Film/film.mkv")));
    }

    #[test]
    fn layouts_are_clamped() {
        let options = TrickplayOptions {
            tile_width: 0,
            tile_height: 10,
            jpeg_quality: 150,
            ..TrickplayOptions::default()
        };
        let layout = layout(&options, 10_000);
        assert_eq!((layout.tile_width, layout.tile_height), (1, 10));
        assert_eq!(layout.jpeg_quality, 100);
    }
}
