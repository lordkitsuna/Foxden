//! `resolve_movies`: the movies in a movies library's media folder, as
//! Jellyfin's `MovieResolver` finds them, for the *arr layout (ADR 0003:
//! no disc rips, multi-part stacks or alternate versions).
//!
//! A folder below the media folder whose only video is one file and whose
//! subfolders are all extras folders is that movie's own folder. Any other
//! folder holds a movie per video file ("mixed"), and its subfolders are
//! searched the same way; so are the files at the media folder's top.

use std::path::Path;
use std::sync::LazyLock;

use jf_naming::Provider;
use jf_naming::TitleYear;
use jf_naming::extensions;
use jf_naming::extras;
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

/// Every movie in the walked media folder, by path.
#[must_use]
pub fn resolve_movies(tree: &FolderTree) -> Vec<ResolvedMovie> {
    let mut movies = Vec::new();
    resolve_folder(tree, tree.root(), true, &mut movies);
    movies.sort_by(|left, right| left.path.cmp(&right.path));
    movies
}

fn resolve_folder(
    tree: &FolderTree,
    folder: &Path,
    is_root: bool,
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
        movies.push(own_folder_movie(tree, folder, video));
        return;
    }
    for video in videos {
        movies.push(mixed_folder_movie(tree, folder, video));
    }
    for subfolder in subfolders {
        resolve_folder(tree, &subfolder.path, false, movies);
    }
}

/// A video file that can be a movie (not an extra or a sample).
fn is_movie_video(name: &str) -> bool {
    extensions::is_video(name) && extras::file_extra_type(name).is_none() && !SAMPLE.is_match(name)
}

fn own_folder_movie(tree: &FolderTree, folder: &Path, video: &ScannedEntry) -> ResolvedMovie {
    let folder_name = folder_files::file_name(folder);
    let parsed = TitleYear::from_name(&folder_name);
    let from_file = TitleYear::from_name(extensions::stem(&video.name()));
    let nfo = folder_files::existing_file(tree, folder, &folder.join(MOVIE_NFO))
        .or_else(|| folder_files::existing_file(tree, folder, &video.path.with_extension("nfo")));
    ResolvedMovie {
        path: video.path.clone(),
        folder: Some(folder.to_path_buf()),
        name: parsed.title.clone(),
        production_year: parsed.year,
        provider_ids: folder_files::provider_ids(&[&parsed, &from_file], MOVIE_PROVIDERS),
        nfo,
        extras: folder_files::folder_extras(tree, folder),
    }
}

fn mixed_folder_movie(tree: &FolderTree, folder: &Path, video: &ScannedEntry) -> ResolvedMovie {
    let parsed = TitleYear::from_name(extensions::stem(&video.name()));
    let from_folder = TitleYear::from_name(&folder_files::file_name(folder));
    ResolvedMovie {
        path: video.path.clone(),
        folder: None,
        name: parsed.title.clone(),
        production_year: parsed.year,
        provider_ids: folder_files::provider_ids(&[&parsed, &from_folder], MOVIE_PROVIDERS),
        nfo: folder_files::existing_file(tree, folder, &video.path.with_extension("nfo")),
        extras: Vec::new(),
    }
}
