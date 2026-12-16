//! `resolve_music`: the artist folders, album folders and tracks of a
//! music library's media folder, as Jellyfin's `MusicArtistResolver`,
//! `MusicAlbumResolver` and `AudioResolver` find them.
//!
//! A folder outside any artist or album is an artist when it holds
//! `artist.nfo`, a release-type folder (`Albums`, `Singles`, ...) or an
//! album folder. Else a folder outside any album is an album when it holds
//! audio files, or only disc folders (`CD1`, `Disc 2`) with music. Other
//! folders are searched further. Every audio file but a `.cue` sheet is a
//! track.

use std::path::Path;
use std::path::PathBuf;

use foxden_naming::TitleYear;
use foxden_naming::extensions;

use crate::resolve::ResolvedAlbum;
use crate::resolve::ResolvedArtist;
use crate::resolve::ResolvedMusic;
use crate::resolve::ResolvedTrack;
use crate::resolve::folder_files;
use crate::walk::FolderTree;

const ARTIST_NFO: &str = "artist.nfo";
const ALBUM_NFO: &str = "album.nfo";

/// `NamingOptions.ArtistSubfolders`: release-type folders in an artist
/// folder (case ignored).
const ARTIST_SUBFOLDERS: &[&str] = &[
    "albums",
    "broadcasts",
    "bootlegs",
    "compilations",
    "dj-mixes",
    "eps",
    "live",
    "mixtapes",
    "others",
    "remixes",
    "singles",
    "soundtracks",
    "spokenwords",
    "streets",
];

/// The artist and album folders a folder is in.
#[derive(Debug, Clone, Copy, Default)]
struct Context<'a> {
    artist: Option<&'a Path>,
    album: Option<&'a Path>,
}

/// Everything in the walked music media folder.
#[must_use]
pub fn resolve_music(tree: &FolderTree) -> ResolvedMusic {
    let mut music = ResolvedMusic::default();
    search_folder(tree, tree.root(), Context::default(), &mut music);
    music
        .artists
        .sort_by(|left, right| left.path.cmp(&right.path));
    music
        .albums
        .sort_by(|left, right| left.path.cmp(&right.path));
    music
        .tracks
        .sort_by(|left, right| left.path.cmp(&right.path));
    music
}

fn search_folder(
    tree: &FolderTree,
    folder: &Path,
    context: Context<'_>,
    music: &mut ResolvedMusic,
) {
    for entry in tree.resolvable(folder) {
        if entry.is_directory {
            resolve_folder(tree, &entry.path, context, music);
        } else if is_track(&entry.name()) {
            music.tracks.push(ResolvedTrack {
                path: entry.path.clone(),
                album: context.album.map(Path::to_path_buf),
                artist: context.artist.map(Path::to_path_buf),
            });
        }
    }
}

fn resolve_folder(
    tree: &FolderTree,
    folder: &Path,
    context: Context<'_>,
    music: &mut ResolvedMusic,
) {
    let name = folder_files::file_name(folder);
    if context.artist.is_none() && context.album.is_none() && is_artist_folder(tree, folder) {
        music.artists.push(ResolvedArtist {
            path: folder.to_path_buf(),
            name,
            nfo: named_file(tree, folder, ARTIST_NFO),
        });
        let inner = Context {
            artist: Some(folder),
            album: None,
        };
        search_folder(tree, folder, inner, music);
    } else if context.album.is_none() && contains_music(tree, folder, true) {
        let parsed = TitleYear::from_name(&name);
        music.albums.push(ResolvedAlbum {
            path: folder.to_path_buf(),
            name: parsed.title,
            production_year: parsed.year,
            artist: context.artist.map(Path::to_path_buf),
            nfo: named_file(tree, folder, ALBUM_NFO),
        });
        let inner = Context {
            artist: context.artist,
            album: Some(folder),
        };
        search_folder(tree, folder, inner, music);
    } else {
        search_folder(tree, folder, context, music);
    }
}

/// An audio file that is a track (`.cue` sheets are not).
fn is_track(name: &str) -> bool {
    extensions::is_audio(name)
        && !extensions::extension(name)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cue"))
}

/// `MusicArtistResolver`: `artist.nfo`, a release-type folder, or an
/// album folder that is not a disc folder.
fn is_artist_folder(tree: &FolderTree, folder: &Path) -> bool {
    tree.resolvable(folder).any(|entry| {
        let name = entry.name();
        if !entry.is_directory {
            return name.eq_ignore_ascii_case(ARTIST_NFO);
        }
        ARTIST_SUBFOLDERS
            .iter()
            .any(|subfolder| subfolder.eq_ignore_ascii_case(&name))
            || (!foxden_naming::is_disc_folder(&name) && contains_music(tree, &entry.path, true))
    })
}

/// `MusicAlbumResolver.ContainsMusic`: audio files here, or (when
/// `subfolders` is allowed) only disc folders among the subfolders with
/// music, and at least one.
fn contains_music(tree: &FolderTree, folder: &Path, subfolders: bool) -> bool {
    let entries: Vec<_> = tree.resolvable(folder).collect();
    if entries
        .iter()
        .any(|entry| !entry.is_directory && extensions::is_audio(&entry.name()))
    {
        return true;
    }
    if !subfolders {
        return false;
    }
    let mut discs = 0;
    for entry in entries.iter().filter(|entry| entry.is_directory) {
        if contains_music(tree, &entry.path, false) {
            if foxden_naming::is_disc_folder(&entry.name()) {
                discs += 1;
            } else {
                return false;
            }
        }
    }
    discs > 0
}

/// `name` in `folder`, case ignored (`ContainsFileSystemEntryByName`).
fn named_file(tree: &FolderTree, folder: &Path, name: &str) -> Option<PathBuf> {
    tree.entries(folder)
        .iter()
        .find(|entry| !entry.is_directory && entry.name().eq_ignore_ascii_case(name))
        .map(|entry| entry.path.clone())
}
