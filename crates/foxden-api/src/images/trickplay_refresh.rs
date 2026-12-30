//! A video's trickplay sets brought up to date (Jellyfin's
//! `TrickplayManager.RefreshTrickplayDataAsync`): cleared when its library
//! turns them off or a refresh replaces them; each configured width
//! kept, imported from sheets already on disk, or made, all missing
//! widths in one pass (ADR 0062); folders without a set removed. One
//! video is made at a time.
//!
//! Every set is made, kept and removed in the server's trickplay folder,
//! whatever the library's `SaveTrickplayWithMedia` says and whether or not
//! the process lock is in force (ADR 0070). A `<video>.trickplay` folder
//! beside the media is only read: [`copy_sets_from_media`] copies its sets
//! in. Nothing is written while the server's trickplay folder overlaps a
//! library folder (set by hand, or through a link made since).

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::Library;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TrickplayInfo;
use foxden_core::ticks;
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
use crate::library::media_folders;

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
    let libraries = state.database.libraries().all().await?;
    refresh_in(state, video, mode, &libraries).await
}

/// [`refresh`] with every library read already (`libraries`), for a
/// task going through many videos.
///
/// # Errors
/// The database fails, or the sets cannot be made or written.
pub async fn refresh_in(
    state: &AppState,
    video: &TrickplayVideo,
    mode: RefreshMode,
    libraries: &[Library],
) -> Result<(), TrickplayRefreshError> {
    let replace = mode == RefreshMode::Replace;
    let options = state.config.server().trickplay_options.clone();
    let interval = options.interval.max(MIN_INTERVAL);
    let Some(Eligible {
        library,
        stream,
        file_stream,
    }) = eligible(state, video, interval, libraries).await?
    else {
        return Ok(());
    };
    if !folders_apart_from_media(state, libraries) {
        return Ok(());
    }
    let media_path = Path::new(&video.path);
    let repository = state.database.trickplay();
    let _one_at_a_time = state.pictures.lock().await;
    // A set not yet moved to a new `TrickplayPath` is kept where it is
    // until the move reaches it (it takes the same lock).
    let directory = state.environment.paths.trickplay.found_item_dir(video.id);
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
        let folder = directory.join(set_folder_name(width, options));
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

/// The folder a set of `width` is made in: named by the tile counts the
/// sheets get ([`layout`]: at least 1), so a configured count below 1
/// finds the sets made, not a folder no set is ever made in.
fn set_folder_name(width: i32, options: &TrickplayOptions) -> String {
    foxden_core::trickplay_folder_name(width, options.tile_width.max(1), options.tile_height.max(1))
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

/// The library in `libraries` that `video` is in, if any.
#[must_use]
pub fn library_of<'a>(libraries: &'a [Library], video: &TrickplayVideo) -> Option<&'a Library> {
    let id = video.library_id?;
    libraries.iter().find(|library| library.id == id)
}

/// The video's library (from `libraries`) and stream, when it can have
/// trickplay (`CanGenerateTrickplay`: a run time of at least one interval,
/// a video stream; in a library).
async fn eligible(
    state: &AppState,
    video: &TrickplayVideo,
    interval: i32,
    libraries: &[Library],
) -> Result<Option<Eligible>, TrickplayRefreshError> {
    let long_enough = video
        .run_time_ticks
        .is_some_and(|ticks| ticks >= i64::from(interval) * ticks::PER_MILLISECOND);
    if !long_enough {
        return Ok(None);
    }
    let Some(library) = library_of(libraries, video) else {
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
        library: library.clone(),
        stream: stream.clone(),
        file_stream,
    }))
}

/// Whether the server's trickplay folders (the one in use, and the one
/// the sets move from) lie apart from every library folder in
/// `libraries`, compared with links resolved; logged when they do not, and
/// nothing is to be written or removed there (ADR 0070).
fn folders_apart_from_media(state: &AppState, libraries: &[Library]) -> bool {
    let mut locations = Vec::new();
    for library in libraries {
        locations.extend(library.locations().into_iter().map(str::to_owned));
    }
    let store = &state.environment.paths.trickplay;
    let mut folders = vec![store.root()];
    folders.extend(store.previous());
    for folder in folders {
        if let Some(location) = media_folders::overlapping(folder, &locations) {
            tracing::error!(
                folder = %folder.display(),
                location,
                "The trickplay folder overlaps a library folder; nothing is written there"
            );
            return false;
        }
    }
    true
}

/// Clears the sets of `videos`, in libraries with trickplay extraction
/// off (as a refresh of each would): their rows in one statement, then
/// the server's folders of the videos that had sets. `libraries` are
/// every library, for the check that those folders lie apart from the
/// media.
///
/// # Errors
/// The database fails.
pub async fn clear_sets(
    state: &AppState,
    videos: &[ItemId],
    libraries: &[Library],
) -> Result<(), TrickplayRefreshError> {
    if videos.is_empty() {
        return Ok(());
    }
    let _one_at_a_time = state.pictures.lock().await;
    let cleared = state.database.trickplay().delete_items(videos).await?;
    if cleared.is_empty() || !folders_apart_from_media(state, libraries) {
        return Ok(());
    }
    let store = &state.environment.paths.trickplay;
    for id in cleared {
        for folder in store.item_dirs(id) {
            remove_folder(&folder).await;
        }
    }
    Ok(())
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

/// Copies `video`'s sets (`sets`) found beside the media into the
/// server's trickplay folder (Jellyfin's `MoveGeneratedTrickplayDataAsync`
/// moves them either way; here they only ever come in): each set whose
/// `<video>.trickplay` folder holds files and that the server's folder
/// lacks is copied, once. The folder beside the media is never changed
/// (ADR 0070). `libraries` are every library.
///
/// # Errors
/// The database fails, or a set cannot be copied.
pub async fn copy_sets_from_media(
    state: &AppState,
    video: &TrickplayVideo,
    sets: &[TrickplayInfo],
    libraries: &[Library],
) -> Result<(), TrickplayRefreshError> {
    let interval = state
        .config
        .server()
        .trickplay_options
        .interval
        .max(MIN_INTERVAL);
    let Some(Eligible { library, .. }) = eligible(state, video, interval, libraries).await? else {
        return Ok(());
    };
    if !library.options.enable_trickplay_image_extraction
        || !folders_apart_from_media(state, libraries)
    {
        return Ok(());
    }
    let _one_at_a_time = state.pictures.lock().await;
    let origin = trickplay_placement::beside_media(Path::new(&video.path));
    let target = state.environment.paths.trickplay.found_item_dir(video.id);
    for set in sets {
        let folder = set.folder_name();
        let copying = origin.join(&folder);
        if sheet_files(&copying).await.is_empty() {
            continue;
        }
        let destination = target.join(&folder);
        if !sheet_files(&destination).await.is_empty() {
            continue;
        }
        copy_folder(&copying, &destination).await?;
        tracing::info!(path = %video.path, to = %target.display(), "Copied trickplay images");
    }
    Ok(())
}

/// Copies the files of `from` (beside the media, only read) to `to` (in
/// the server's folder), replacing it. The set reaches `<to>.partial`
/// first, so a failed copy leaves `to` as it was.
async fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    let mut staging = to.as_os_str().to_owned();
    staging.push(".partial");
    let staging = PathBuf::from(staging);
    remove_folder(&staging).await;
    tokio::fs::create_dir_all(&staging).await?;
    let mut entries = tokio::fs::read_dir(from).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_file() {
            tokio::fs::copy(entry.path(), staging.join(entry.file_name())).await?;
        }
    }
    remove_folder(to).await;
    tokio::fs::rename(&staging, to).await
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
        assert_eq!(
            set_folder_name(320, &options),
            "320 - 1x10",
            "where the sheets of that layout are written"
        );
    }
}
