//! `ResolvedMusic`: the artist and album folders and tracks found in a
//! music library's folders, before they become items. Names and numbers
//! of tracks and albums come from the embedded tags at scan time; the
//! folder names here are only the fallback.

use std::path::PathBuf;

/// An artist folder (`MusicArtist`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedArtist {
    pub path: PathBuf,
    /// The folder name.
    pub name: String,
    /// `artist.nfo`.
    pub nfo: Option<PathBuf>,
}

/// An album folder (`MusicAlbum`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAlbum {
    pub path: PathBuf,
    /// The folder name without a trailing `(Year)`.
    pub name: String,
    pub production_year: Option<i32>,
    /// The artist folder it is in, if any.
    pub artist: Option<PathBuf>,
    /// `album.nfo`.
    pub nfo: Option<PathBuf>,
}

/// An audio file (`Audio`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTrack {
    pub path: PathBuf,
    /// The album folder it is in (disc folders included), if any.
    pub album: Option<PathBuf>,
    /// The artist folder it is in, if any.
    pub artist: Option<PathBuf>,
}

/// Everything found in a music library's media folder, each list by path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedMusic {
    pub artists: Vec<ResolvedArtist>,
    pub albums: Vec<ResolvedAlbum>,
    pub tracks: Vec<ResolvedTrack>,
}
