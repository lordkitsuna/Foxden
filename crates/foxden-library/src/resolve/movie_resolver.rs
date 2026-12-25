//! `resolve_movies`: the movies in a movies library's media folder, as
//! Jellyfin's `MovieResolver` finds them, for the *arr layout (ADR 0003:
//! no disc rips or multi-part stacks).
//!
//! A movie's other versions are the videos beside it named as it is with
//! ` - {name}` at the end (ADR 0080); they are not movies of their own.
//! A folder below the media folder whose only movie is one file and whose
//! subfolders are all extras (or ignored) folders is that movie's own
//! folder. Any other folder, one with a `Subs` folder too, holds a movie
//! per video file ("mixed", named after the file), and its subfolders are
//! searched the same way; so are the files at the media folder's top.
//!
//! `resolve_music_videos` finds a music videos library's videos the same
//! way, named after their files as they are (`parseName` false: no year
//! or tags taken out).

use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use foxden_naming::Provider;
use foxden_naming::TitleYear;
use foxden_naming::extensions;
use foxden_naming::extras;
use foxden_naming::versions;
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
    let groups = version_groups(videos, naming);
    if let ([group], []) = (groups.as_slice(), subfolders.as_slice())
        && !is_root
    {
        movies.push(own_folder_movie(tree, folder, group, naming));
        return;
    }
    for group in &groups {
        movies.push(mixed_folder_movie(tree, folder, group, naming));
    }
    for subfolder in subfolders {
        resolve_folder(tree, &subfolder.path, false, naming, movies);
    }
}

/// A movie's main video and its other versions' files.
struct VideoGroup<'a> {
    main: &'a ScannedEntry,
    versions: Vec<PathBuf>,
}

/// `videos` as main files, each with its versions' paths (ADR 0080).
/// Music videos have no versions: `Artist - Song - Live` is a song of
/// its own. A name ending in a year extends a name without one only as
/// another movie (`Mission Impossible - Fallout (2018)` beside
/// `Mission Impossible`), as Jellyfin groups only videos of one year.
fn version_groups(videos: Vec<&ScannedEntry>, naming: Naming) -> Vec<VideoGroup<'_>> {
    let mains = if naming == Naming::FileName {
        vec![None; videos.len()]
    } else {
        let names: Vec<String> = videos.iter().map(|video| video.name()).collect();
        let stems: Vec<&str> = names.iter().map(|name| extensions::stem(name)).collect();
        let mut mains = versions::main_files(&stems);
        for (index, main) in mains.iter_mut().enumerate() {
            let another_movie = main.is_some_and(|main| {
                TitleYear::from_name(stems[main]).year.is_none()
                    && TitleYear::from_name(stems[index]).year.is_some()
            });
            if another_movie {
                *main = None;
            }
        }
        mains
    };
    let mut groups = Vec::new();
    let mut group_of = vec![None; videos.len()];
    for (index, video) in videos.iter().enumerate() {
        if mains[index].is_none() {
            group_of[index] = Some(groups.len());
            groups.push(VideoGroup {
                main: video,
                versions: Vec::new(),
            });
        }
    }
    for (index, video) in videos.iter().enumerate() {
        if let Some(group) = mains[index].and_then(|main| group_of[main]) {
            groups[group].versions.push(video.path.clone());
        }
    }
    groups
}

/// A video file that can be a movie (not an extra or a sample).
pub(crate) fn is_movie_video(name: &str) -> bool {
    extensions::is_video(name) && extras::file_extra_type(name).is_none() && !SAMPLE.is_match(name)
}

fn own_folder_movie(
    tree: &FolderTree,
    folder: &Path,
    group: &VideoGroup<'_>,
    naming: Naming,
) -> ResolvedMovie {
    let video = group.main;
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
        versions: group.versions.clone(),
    }
}

fn mixed_folder_movie(
    tree: &FolderTree,
    folder: &Path,
    group: &VideoGroup<'_>,
    naming: Naming,
) -> ResolvedMovie {
    let video = group.main;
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
        versions: group.versions.clone(),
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
