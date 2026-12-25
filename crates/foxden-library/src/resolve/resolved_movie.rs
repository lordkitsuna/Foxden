//! `ResolvedMovie`: a movie found in a library's folders, before it
//! becomes an item.

use std::path::PathBuf;

use foxden_core::ExtraType;
use foxden_core::ProviderIds;

/// An extra (trailer, featurette, theme song, ...) owned by a movie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedExtra {
    pub path: PathBuf,
    pub extra_type: ExtraType,
}

/// A movie: its main video file, in its own folder or among other
/// files, and the files of its other versions beside it (ADR 0080).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMovie {
    /// The video file (the item's path).
    pub path: PathBuf,
    /// The movie's own folder; `None` when it shares a folder with other
    /// movies (Jellyfin's `IsInMixedFolder`).
    pub folder: Option<PathBuf>,
    /// From the folder (own folder) or file name, without year and ID
    /// tags; the NFO replaces it.
    pub name: String,
    pub production_year: Option<i32>,
    /// `Tmdb`/`Imdb` from ID tags in the names.
    pub provider_ids: ProviderIds,
    /// The NFO to read: `movie.nfo` (own folder), else `<video stem>.nfo`.
    pub nfo: Option<PathBuf>,
    /// Extras in the movie's own folder.
    pub extras: Vec<ResolvedExtra>,
    /// Its other versions' files (`<main stem> - <name>.<ext>`), by path.
    pub versions: Vec<PathBuf>,
}
