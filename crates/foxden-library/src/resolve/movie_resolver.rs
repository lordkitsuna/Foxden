//! `resolve_movies`: the movies in a movies library's media folder, as
//! Jellyfin's `MovieResolver` finds them, for the *arr layout (ADR 0003:
//! no disc rips, multi-part stacks or alternate versions).
//!
//! A folder below the media folder whose only video is one file and whose
//! subfolders are all extras (or ignored) folders is that movie's own
//! folder. Any other folder, one with a `Subs` folder too, holds a movie
//! per video file ("mixed", named after the file), and its subfolders are
//! searched the same way; so are the files at the media folder's top.
//!
//! `resolve_music_videos` finds a music videos library's videos the same
//! way, named after their files as they are (`parseName` false: no year
//! or tags taken out).

use std::path::Path;
use std::sync::LazyLock;

use foxden_naming::Provider;
use foxden_naming::TitleYear;
use foxden_naming::extensions;
use foxden_naming::extras;
use regex::Regex;

use crate::resolve::ResolvedMovie;
use crate::resolve::folder_files;
use crate::walk::FolderTree;
use crate::walk::ScannedEntry;

/// `MovieResolver.IsIgnoredRegex`: such files are never movies.
static SAMPLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bsample\b").expect("built-in pattern compiles"));

/// `movie.nfo`, read only for a movie in its own folder.
const MOVIE_NFO: &str = "movie.nfo";

/// The ID tags movies take (`SetProviderIdsFromPath`).
const MOVIE_PROVIDERS: &[Provider] = &[Provider::Tmdb, Provider::Imdb];

/// How a resolved video is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// A movie: its folder's or file's title and year.
    TitleYear,
    /// A music video: its file name without the extension.
    FileName,
}

/// Every movie in the walked media folder, by path.
#[must_use]
pub fn resolve_movies(tree: &FolderTree) -> Vec<ResolvedMovie> {
    resolve_videos(tree, Naming::TitleYear)
}

/// Every music video in the walked media folder, by path.
#[must_use]
pub fn resolve_music_videos(tree: &FolderTree) -> Vec<ResolvedMovie> {
    resolve_videos(tree, Naming::FileName)
}

fn resolve_videos(tree: &FolderTree, naming: Naming) -> Vec<ResolvedMovie> {
    let mut movies = Vec::new();
    resolve_folder(tree, tree.root(), true, naming, &mut movies);
    movies.sort_by(|left, right| left.path.cmp(&right.path));
    movies
}

fn resolve_folder(
    tree: &FolderTree,
    folder: &Path,
    is_root: bool,
    naming: Naming,
    movies: &mut Vec<ResolvedMovie>,
) {
    let mut videos = Vec::new();
    let mut subfolders = Vec::new();
    for entry in tree.resolvable(folder) {
        let name = entry.name();
        if entry.is_directory {
            // Extras folders below the top level are already ignored.
            subfolders.push(entry);
        } else if is_movie_video(&name) {
            videos.push(entry);
        }
    }
    if let ([video], []) = (videos.as_slice(), subfolders.as_slice())
        && !is_root
    {
        movies.push(own_folder_movie(tree, folder, video, naming));
        return;
    }
    for video in videos {
        movies.push(mixed_folder_movie(tree, folder, video, naming));
    }
    for subfolder in subfolders {
        resolve_folder(tree, &subfolder.path, false, naming, movies);
    }
}

/// A video file that can be a movie (not an extra or a sample).
pub(crate) fn is_movie_video(name: &str) -> bool {
    extensions::is_video(name) && extras::file_extra_type(name).is_none() && !SAMPLE.is_match(name)
}

fn own_folder_movie(
    tree: &FolderTree,
    folder: &Path,
    video: &ScannedEntry,
    naming: Naming,
) -> ResolvedMovie {
    let folder_name = folder_files::file_name(folder);
    let parsed = TitleYear::from_name(&folder_name);
    let from_file = TitleYear::from_name(extensions::stem(&video.name()));
    let nfo = folder_files::existing_file(tree, folder, &folder.join(MOVIE_NFO))
        .or_else(|| folder_files::existing_file(tree, folder, &video.path.with_extension("nfo")));
    let (name, production_year) = named(naming, &parsed, video);
    ResolvedMovie {
        path: video.path.clone(),
        folder: Some(folder.to_path_buf()),
        name,
        production_year,
        provider_ids: folder_files::provider_ids(&[&parsed, &from_file], MOVIE_PROVIDERS),
        nfo,
        extras: folder_files::folder_extras(tree, folder),
    }
}

fn mixed_folder_movie(
    tree: &FolderTree,
    folder: &Path,
    video: &ScannedEntry,
    naming: Naming,
) -> ResolvedMovie {
    let parsed = TitleYear::from_name(extensions::stem(&video.name()));
    let from_folder = TitleYear::from_name(&folder_files::file_name(folder));
    let (name, production_year) = named(naming, &parsed, video);
    ResolvedMovie {
        path: video.path.clone(),
        folder: None,
        name,
        production_year,
        provider_ids: folder_files::provider_ids(&[&parsed, &from_folder], MOVIE_PROVIDERS),
        nfo: folder_files::existing_file(tree, folder, &video.path.with_extension("nfo")),
        extras: Vec::new(),
    }
}

/// The name and year: `parsed`'s for a movie, the file's name for a
/// music video (Jellyfin names it after its file even in its own
/// folder).
fn named(naming: Naming, parsed: &TitleYear, video: &ScannedEntry) -> (String, Option<i32>) {
    match naming {
        Naming::TitleYear => (parsed.title.clone(), parsed.year),
        Naming::FileName => (extensions::stem(&video.name()).to_owned(), None),
    }
}
