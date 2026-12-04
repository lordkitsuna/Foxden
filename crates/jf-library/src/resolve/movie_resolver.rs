//! `resolve_movies`: the movies in a movies library's media folder, as
//! Jellyfin's `MovieResolver` finds them, for the *arr layout (ADR 0003:
//! no disc rips, multi-part stacks or alternate versions).
//!
//! A folder below the media folder whose only video is one file and whose
//! subfolders are all extras folders is that movie's own folder. Any other
//! folder holds a movie per video file ("mixed"), and its subfolders are
//! searched the same way; so are the files at the media folder's top.

use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use jf_core::ProviderIds;
use jf_naming::TitleYear;
use jf_naming::extensions;
use jf_naming::extras;
use regex::Regex;

use crate::resolve::ResolvedExtra;
use crate::resolve::ResolvedMovie;
use crate::walk::FolderTree;
use crate::walk::ScannedEntry;

/// `MovieResolver.IsIgnoredRegex`: such files are never movies.
static SAMPLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bsample\b").expect("built-in pattern compiles"));

/// `movie.nfo`, read only for a movie in its own folder.
const MOVIE_NFO: &str = "movie.nfo";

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
    let folder_name = file_name(folder);
    let parsed = TitleYear::from_name(&folder_name);
    let from_file = TitleYear::from_name(extensions::stem(&video.name()));
    let nfo = existing_file(tree, folder, &folder.join(MOVIE_NFO))
        .or_else(|| existing_file(tree, folder, &video.path.with_extension("nfo")));
    ResolvedMovie {
        path: video.path.clone(),
        folder: Some(folder.to_path_buf()),
        name: parsed.title.clone(),
        production_year: parsed.year,
        provider_ids: provider_ids(&[&parsed, &from_file]),
        nfo,
        extras: folder_extras(tree, folder),
    }
}

fn mixed_folder_movie(tree: &FolderTree, folder: &Path, video: &ScannedEntry) -> ResolvedMovie {
    let parsed = TitleYear::from_name(extensions::stem(&video.name()));
    let from_folder = TitleYear::from_name(&file_name(folder));
    ResolvedMovie {
        path: video.path.clone(),
        folder: None,
        name: parsed.title.clone(),
        production_year: parsed.year,
        provider_ids: provider_ids(&[&parsed, &from_folder]),
        nfo: existing_file(tree, folder, &video.path.with_extension("nfo")),
        extras: Vec::new(),
    }
}

/// `SetProviderIdsFromPath`: TMDb and IMDb tags, the first name that has
/// one winning.
fn provider_ids(names: &[&TitleYear]) -> ProviderIds {
    let mut ids = ProviderIds::default();
    for name in names {
        for tag in &name.provider_ids {
            let provider = match tag.provider {
                jf_naming::Provider::Tmdb => "Tmdb",
                jf_naming::Provider::Imdb => "Imdb",
                jf_naming::Provider::Tvdb => continue,
            };
            if ids.get(provider).is_none() {
                ids.set(provider, &tag.id);
            }
        }
    }
    ids
}

/// Extras in a movie's own folder: `trailer.`/`sample.<video>` and
/// `theme.<audio>` files, and the media files in its extras folders.
fn folder_extras(tree: &FolderTree, folder: &Path) -> Vec<ResolvedExtra> {
    let mut found = Vec::new();
    for entry in tree.entries(folder) {
        let name = entry.name();
        if entry.is_directory {
            let Some(extra_type) = extras::folder_extra_type(&name) else {
                continue;
            };
            for file in tree.resolvable(&entry.path) {
                let file_name = file.name();
                if !file.is_directory
                    && (extensions::is_video(&file_name) || extensions::is_audio(&file_name))
                {
                    found.push(ResolvedExtra {
                        path: file.path.clone(),
                        extra_type,
                    });
                }
            }
        } else if let Some(extra_type) = extras::file_extra_type(&name)
            && !crate::ignore::is_ignored_path(&entry.path.to_string_lossy())
        {
            found.push(ResolvedExtra {
                path: entry.path.clone(),
                extra_type,
            });
        }
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}

/// `path` when the walk saw it as a file in `folder` (exact name, as
/// Jellyfin's `GetFile` on Linux).
fn existing_file(tree: &FolderTree, folder: &Path, path: &Path) -> Option<PathBuf> {
    tree.entries(folder)
        .iter()
        .find(|entry| !entry.is_directory && entry.path == path)
        .map(|entry| entry.path.clone())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
