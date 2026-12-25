//! `ResolvedSeries`: a series found in a TV library's folders, with its
//! seasons and episodes, before they become items.

use std::path::PathBuf;

use chrono::NaiveDate;
use foxden_core::ProviderIds;

use crate::resolve::ResolvedExtra;

/// A season folder of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSeason {
    pub path: PathBuf,
    /// From the folder name (`Season 01` → 1, `Specials` → 0).
    pub index_number: Option<i32>,
    /// `Season N`, the library's season-zero name, or the folder name.
    pub name: String,
    /// `season.nfo`.
    pub nfo: Option<PathBuf>,
}

/// An episode file. The numbers come from its name (and season folder);
/// the episode NFO, when there is one, replaces them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEpisode {
    pub path: PathBuf,
    /// The season folder it is in, at any depth.
    pub season: PathBuf,
    /// The title after the numbering, else the file stem.
    pub name: String,
    pub parent_index_number: Option<i32>,
    pub index_number: Option<i32>,
    /// Last episode of a multi-episode file.
    pub index_number_end: Option<i32>,
    /// Daily episodes: the air date in the name.
    pub premiere_date: Option<NaiveDate>,
    /// `<video stem>.nfo`.
    pub nfo: Option<PathBuf>,
    /// Its other versions' files (`<main stem> - <name>.<ext>`, ADR
    /// 0080), by path.
    pub versions: Vec<PathBuf>,
}

/// A series folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSeries {
    pub path: PathBuf,
    /// From the folder name, without year and ID tags.
    pub name: String,
    pub production_year: Option<i32>,
    /// `Tvdb`/`Tmdb`/`Imdb` from ID tags in the folder name.
    pub provider_ids: ProviderIds,
    /// `tvshow.nfo`.
    pub nfo: Option<PathBuf>,
    pub seasons: Vec<ResolvedSeason>,
    pub episodes: Vec<ResolvedEpisode>,
    /// Extras in the series folder.
    pub extras: Vec<ResolvedExtra>,
}
