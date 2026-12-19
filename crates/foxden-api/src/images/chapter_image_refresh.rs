//! `refresh`: a video's chapter pictures brought up to date, as Jellyfin's
//! `ChapterManager.RefreshChapterImages` does: pictures found on disk are
//! linked, missing ones taken (all in one pass over the file,
//! `foxden_media::chapter_pictures`), a library without extraction loses its
//! links, and pictures no chapter uses are deleted.

use std::io;
use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::IMAGE_EXTENSIONS;
use foxden_core::Item;
use foxden_core::MediaStreamType;
use foxden_core::ServerPaths;
use foxden_media::chapter_pictures;
use foxden_media::chapter_pictures::ChapterPictureRequest;
use foxden_media::file_position;
use foxden_media::sample_point::ThumbnailSize;
use foxden_model::generated::enums::ImageResolution;

use crate::AppState;
use crate::images::trickplay_refresh;
use crate::rustpiped::remote_playback;

/// .NET ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// Where the first chapter's picture is taken when it starts at zero (a
/// black opening frame is likely there): fifteen seconds in.
const FIRST_CHAPTER_TICKS: i64 = 15 * TICKS_PER_SECOND;
/// The pictures' JPEG quality.
const JPEG_QUALITY: u8 = 90;

/// Why a refresh stopped.
#[derive(Debug, thiserror::Error)]
pub enum ChapterRefreshError {
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
    #[error("cannot write a chapter picture: {0}")]
    Write(#[from] io::Error),
}

/// Whether a refresh may take missing pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extraction {
    /// Takes them (where the library allows it).
    Allowed,
    /// Only links and clears (a video that failed before, or a scan in a
    /// library that does not extract during scans).
    Skipped,
}

/// How a refresh went (`RefreshChapterImages`'s result).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterOutcome {
    Done,
    /// A picture could not be taken; the later ones were not tried.
    Failed,
}

/// Brings `item`'s chapter pictures up to date.
///
/// # Errors
/// The database fails, or a picture cannot be written.
pub async fn refresh(
    state: &AppState,
    item: &Item,
    extraction: Extraction,
) -> Result<ChapterOutcome, ChapterRefreshError> {
    if remote_playback::video_of(item).is_some() {
        // rustpiped's chapter pictures are addresses, not files to keep.
        return Ok(ChapterOutcome::Done);
    }
    let id = item.id;
    let items = state.database.items();
    let Some(media) = items.media_of(&[id]).await?.remove(&id) else {
        return Ok(ChapterOutcome::Done);
    };
    if media.chapters.is_empty() {
        return Ok(ChapterOutcome::Done);
    }
    // One sampling job at a time, and one refresh of a video's folder.
    let _one_at_a_time = state.pictures.lock().await;
    let library = match item.links.top_parent_id {
        Some(library) => state.database.libraries().get(library).await?,
        None => None,
    };
    let enabled = library.is_some_and(|library| library.options.enable_chapter_image_extraction);
    // The video stream's position in the file (the stored numbering
    // counts sidecar streams first).
    let stream = media
        .streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Video)
        .and_then(|stream| file_position::file_position(&media.streams, stream.index));
    // A placeholder is a virtual item; a stored file is complete media.
    let eligible = enabled
        && !item.is_virtual
        && !item.path.as_deref().is_some_and(is_shortcut)
        && stream.is_some();
    let average = average_gap(&media.chapters);
    let extract = extraction == Extraction::Allowed && eligible && average >= TICKS_PER_SECOND;
    if extraction == Extraction::Allowed && eligible && !extract {
        tracing::info!(
            name = %item.names.name,
            average,
            "Skipping chapter image extraction: chapters closer than a second on average"
        );
    }
    let folder = ServerPaths::chapter_images_dir(&state.environment.paths.metadata_dir(), id);
    let on_disk = files_in(&folder).await;
    let mut chapters = media.chapters;
    let rules = Rules { enabled, extract };
    let plan = plan(item, &mut chapters, &folder, &on_disk, rules).await;
    let mut changed = plan.changed;
    let mut outcome = ChapterOutcome::Done;
    if let (Some(stream), false) = (stream, plan.wanted.is_empty()) {
        outcome = take(state, item, stream, &plan.wanted, &mut chapters).await?;
        changed = true;
    }
    if changed {
        items.save_chapter_images(id, &chapters).await?;
    }
    delete_dead(&on_disk, &chapters).await;
    Ok(outcome)
}

/// What a library and a refresh allow.
#[derive(Debug, Clone, Copy)]
struct Rules {
    /// The library extracts chapter pictures (else links are dropped).
    enabled: bool,
    /// Missing pictures are taken now.
    extract: bool,
}

/// A picture to take.
struct Wanted {
    chapter: usize,
    path: PathBuf,
    /// Where in the video, in ticks.
    time: i64,
}

/// What pass one found.
struct Plan {
    wanted: Vec<Wanted>,
    /// Whether a chapter's link changed.
    changed: bool,
}

/// Links pictures found on disk, clears links where none may be, and
/// lists the pictures to take; chapters from the run time on are left
/// alone.
async fn plan(
    item: &Item,
    chapters: &mut [Chapter],
    folder: &Path,
    on_disk: &[PathBuf],
    rules: Rules,
) -> Plan {
    let run_time = item.run_time_ticks.unwrap_or(0);
    let date_ticks = foxden_core::dotnet_date::ticks(item.dates.date_modified);
    let mut plan = Plan {
        wanted: Vec::new(),
        changed: false,
    };
    for (index, chapter) in chapters.iter_mut().enumerate() {
        let start = chapter.start_position_ticks;
        if start >= run_time {
            tracing::info!(name = %item.names.name, "Stopping chapter extraction: a chapter starts past the run time");
            break;
        }
        // `PathManager.GetChapterImagePath`.
        let path = folder.join(format!("{date_ticks}_{start}.jpg"));
        let linked = chapter
            .image
            .as_ref()
            .is_some_and(|image| same_path(Path::new(&image.path), &path));
        if !on_disk.iter().any(|file| same_path(file, &path)) {
            if rules.extract {
                let time = if start == 0 {
                    FIRST_CHAPTER_TICKS.min(run_time)
                } else {
                    start
                };
                plan.wanted.push(Wanted {
                    chapter: index,
                    path,
                    time,
                });
            } else if chapter.image.take().is_some() {
                plan.changed = true;
            }
        } else if !linked {
            chapter.image = Some(ChapterImage {
                date_modified: written_at(&path).await,
                path: path.to_string_lossy().into_owned(),
            });
            plan.changed = true;
        } else if !rules.enabled {
            chapter.image = None;
            plan.changed = true;
        }
    }
    plan
}

/// `GetImageResolutionParameter`'s box for `resolution` (`None` for
/// `MatchSource`).
fn resolution_box(resolution: ImageResolution) -> Option<ThumbnailSize> {
    let (width, height) = match resolution {
        ImageResolution::P144 => (256, 144),
        ImageResolution::P240 => (426, 240),
        ImageResolution::P360 => (640, 360),
        ImageResolution::P480 => (854, 480),
        ImageResolution::P720 => (1280, 720),
        ImageResolution::P1080 => (1920, 1080),
        ImageResolution::P1440 => (2560, 1440),
        ImageResolution::P2160 => (3840, 2160),
        _ => return None,
    };
    Some(ThumbnailSize { width, height })
}

/// Takes the `wanted` pictures in one pass and links them; the first one
/// missing stops the rest (Jellyfin stops at the first failure).
async fn take(
    state: &AppState,
    item: &Item,
    stream: usize,
    wanted: &[Wanted],
    chapters: &mut [Chapter],
) -> Result<ChapterOutcome, ChapterRefreshError> {
    let Some(path) = item.path.as_deref() else {
        return Ok(ChapterOutcome::Failed);
    };
    tracing::info!(name = %item.names.name, path, "Extracting chapter images");
    let request = ChapterPictureRequest {
        path: PathBuf::from(path),
        stream,
        times: wanted.iter().map(|wanted| wanted.time).collect(),
        jpeg_quality: JPEG_QUALITY,
        max_size: resolution_box(state.config.server().chapter_image_resolution),
    };
    let backends = trickplay_refresh::backends(state);
    let pictures = match chapter_pictures::extract(&request, &backends).await {
        Ok(pictures) => pictures,
        Err(error) => {
            tracing::error!(path, %error, "Error extracting chapter images");
            return Ok(ChapterOutcome::Failed);
        }
    };
    for (wanted, picture) in wanted.iter().zip(pictures) {
        let Some(picture) = picture else {
            tracing::error!(
                path,
                time = wanted.time,
                "Error extracting chapter images: no picture"
            );
            return Ok(ChapterOutcome::Failed);
        };
        write(&wanted.path, &picture).await?;
        chapters[wanted.chapter].image = Some(ChapterImage {
            date_modified: written_at(&wanted.path).await,
            path: wanted.path.to_string_lossy().into_owned(),
        });
    }
    Ok(ChapterOutcome::Done)
}

/// Writes `bytes` to `path` through `<path>.partial`.
pub(crate) async fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    tokio::fs::write(&partial, bytes).await?;
    tokio::fs::rename(&partial, path).await
}

/// `GetAverageDurationBetweenChapters`: the gaps' sum over the number of
/// chapters (not gaps), zero for fewer than two.
fn average_gap(chapters: &[Chapter]) -> i64 {
    if chapters.len() < 2 {
        return 0;
    }
    let mut sum = 0_i64;
    for pair in chapters.windows(2) {
        sum += pair[1].start_position_ticks - pair[0].start_position_ticks;
    }
    sum / i64::try_from(chapters.len()).unwrap_or(i64::MAX)
}

/// Whether the file is a shortcut (`.strm`), which has no frames here.
pub(crate) fn is_shortcut(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("strm"))
}

/// The files in `folder` (none when it is missing).
async fn files_in(folder: &Path) -> Vec<PathBuf> {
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

/// `DeleteDeadImages`: the pictures on disk no chapter links, and pictures
/// a stopped refresh left half written (`.partial`).
async fn delete_dead(on_disk: &[PathBuf], chapters: &[Chapter]) {
    for file in on_disk {
        let linked = chapters.iter().any(|chapter| {
            chapter
                .image
                .as_ref()
                .is_some_and(|image| same_path(Path::new(&image.path), file))
        });
        let partial = file
            .extension()
            .is_some_and(|extension| extension == "partial");
        if linked || !(is_image(file) || partial) {
            continue;
        }
        tracing::debug!(path = %file.display(), "Deleting dead chapter image");
        if let Err(error) = tokio::fs::remove_file(file).await {
            tracing::error!(path = %file.display(), %error, "Error deleting a chapter image");
        }
    }
}

/// Whether the file has one of Jellyfin's image extensions.
fn is_image(path: &Path) -> bool {
    let Some(extension) = path.extension() else {
        return false;
    };
    let extension = format!(".{}", extension.to_string_lossy());
    IMAGE_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(&extension))
}

/// Paths compared as Jellyfin does (ordinal, ignoring case).
fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

/// The file's write time (.NET's minimum when it cannot be read).
async fn written_at(path: &Path) -> DateTime<Utc> {
    tokio::fs::metadata(path)
        .await
        .and_then(|metadata| metadata.modified())
        .map_or_else(|_| foxden_core::dotnet_date::min_value(), DateTime::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapters(seconds: &[i64]) -> Vec<Chapter> {
        let mut chapters = Vec::new();
        for &second in seconds {
            chapters.push(Chapter {
                start_position_ticks: second * TICKS_PER_SECOND,
                ..Chapter::default()
            });
        }
        chapters
    }

    #[test]
    fn the_average_gap_divides_by_the_chapters() {
        assert_eq!(average_gap(&chapters(&[0])), 0, "one chapter");
        // Gaps of 2 s and 1 s over three chapters: 1 s.
        assert_eq!(average_gap(&chapters(&[0, 2, 3])), TICKS_PER_SECOND);
    }

    #[test]
    fn shortcuts_and_images_by_extension() {
        assert!(is_shortcut("/m/Heat.STRM"));
        assert!(!is_shortcut("/m/Heat.mkv"));
        assert!(is_image(Path::new("/c/1_0.JPG")));
        assert!(!is_image(Path::new("/c/1_0.jpg.partial")));
        assert!(!is_image(Path::new("/c/notes")));
    }
}
