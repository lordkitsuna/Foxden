//! `resolve_series`: the series, seasons and episodes of a TV library's
//! media folder, as Jellyfin's `SeriesResolver`, `SeasonResolver` and
//! `EpisodeResolver` find them, for the *arr layout (ADR 0003).
//!
//! Every folder at the top is a series. A folder in a series folder is a
//! season when its name is a season name (`Season 01`, `Specials`). Every
//! video below a season folder that is not an extra is an episode, nested
//! folders included. Videos anywhere else in a series folder (loose in it,
//! or in a folder that is no season) are skipped, where Jellyfin makes
//! virtual seasons for them: Sonarr always uses season folders, so these
//! are files put there by hand, and skipping them (logged) asks for them
//! to be moved rather than showing a series with unreachable episodes.
//! Files at the top of the media folder belong to no series and are
//! skipped too.
//!
//! `resolve_mixed_series` finds the series of a mixed library, whose
//! other folders hold movies.

use std::path::Path;
use std::path::PathBuf;

use foxden_naming::EpisodeFileName;
use foxden_naming::EpisodeNumbering;
use foxden_naming::Provider;
use foxden_naming::TitleYear;
use foxden_naming::extensions;
use foxden_naming::extras;
use foxden_naming::versions;

use crate::resolve::ResolvedEpisode;
use crate::resolve::ResolvedSeason;
use crate::resolve::ResolvedSeries;
use crate::resolve::folder_files;
use crate::walk::FolderTree;
use crate::walk::ScannedEntry;

const SERIES_NFO: &str = "tvshow.nfo";
const SEASON_NFO: &str = "season.nfo";

/// The ID tags series take (`SeriesResolver.SetProviderIdFromPath`).
const SERIES_PROVIDERS: &[Provider] = &[Provider::Imdb, Provider::Tvdb, Provider::Tmdb];

/// Every series in the walked media folder, by path. `season_zero_name`
/// is the library's `SeasonZeroDisplayName`.
#[must_use]
pub fn resolve_series(tree: &FolderTree, season_zero_name: &str) -> Vec<ResolvedSeries> {
    let mut found = Vec::new();
    for entry in tree.resolvable(tree.root()) {
        if entry.is_directory {
            found.push(series(tree, &entry.path, season_zero_name));
        }
    }
    found
}

/// The series of a mixed movies and shows library's media folder, as
/// Jellyfin's `SeriesResolver` finds them without a collection type: a
/// folder below the media folder holding `tvshow.nfo` or a season folder
/// (`Specials` counts here too), at any depth outside other series.
#[must_use]
pub fn resolve_mixed_series(tree: &FolderTree, season_zero_name: &str) -> Vec<ResolvedSeries> {
    let mut found = Vec::new();
    find_series_folders(tree, tree.root(), season_zero_name, &mut found);
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}

fn find_series_folders(
    tree: &FolderTree,
    folder: &Path,
    season_zero_name: &str,
    found: &mut Vec<ResolvedSeries>,
) {
    for entry in tree.resolvable(folder) {
        if !entry.is_directory || extras::folder_extra_type(&entry.name()).is_some() {
            continue;
        }
        if is_series_folder(tree, &entry.path) {
            found.push(series(tree, &entry.path, season_zero_name));
        } else {
            find_series_folders(tree, &entry.path, season_zero_name, found);
        }
    }
}

/// Whether a folder of an untyped library is a series.
fn is_series_folder(tree: &FolderTree, folder: &Path) -> bool {
    tree.resolvable(folder).any(|entry| {
        let name = entry.name();
        if entry.is_directory {
            foxden_naming::season_folder_number(&name).is_some()
        } else {
            name.eq_ignore_ascii_case(SERIES_NFO)
        }
    })
}

fn series(tree: &FolderTree, folder: &Path, season_zero_name: &str) -> ResolvedSeries {
    let parsed = TitleYear::from_name(&folder_files::file_name(folder));
    let mut resolved = ResolvedSeries {
        path: folder.to_path_buf(),
        name: parsed.title.clone(),
        production_year: parsed.year,
        provider_ids: folder_files::provider_ids(&[&parsed], SERIES_PROVIDERS),
        nfo: folder_files::existing_file(tree, folder, &folder.join(SERIES_NFO)),
        seasons: Vec::new(),
        episodes: Vec::new(),
        extras: folder_files::folder_extras(tree, folder),
    };
    let mut skipped = 0_usize;
    for entry in tree.resolvable(folder) {
        if !entry.is_directory {
            skipped += usize::from(is_episode_file(&entry.name()));
            continue;
        }
        let name = entry.name();
        match foxden_naming::season_folder_number(&name)
            .and_then(|number| i32::try_from(number).ok())
        {
            Some(number) => {
                resolved.seasons.push(ResolvedSeason {
                    path: entry.path.clone(),
                    index_number: Some(number),
                    name: season_name(number, season_zero_name),
                    nfo: folder_files::existing_file(
                        tree,
                        &entry.path,
                        &entry.path.join(SEASON_NFO),
                    ),
                });
                let season = SeasonFolder {
                    path: &entry.path,
                    number,
                };
                collect_episodes(tree, &entry.path, season, &mut resolved);
            }
            None => skipped += videos_below(tree, &entry.path),
        }
    }
    if skipped > 0 {
        tracing::warn!(
            series = %folder.display(),
            files = skipped,
            "videos outside season folders skipped; move them into a Season NN folder"
        );
    }
    resolved
        .episodes
        .sort_by(|left, right| left.path.cmp(&right.path));
    resolved
}

/// The season folder an episode is in.
#[derive(Debug, Clone, Copy)]
struct SeasonFolder<'a> {
    path: &'a Path,
    number: i32,
}

/// `NameSeasonNumber` (en-US) or the season-zero name.
fn season_name(number: i32, season_zero_name: &str) -> String {
    if number == 0 {
        season_zero_name.to_owned()
    } else {
        format!("Season {number}")
    }
}

/// Whether a file named `name` would be an episode: a video, no extra.
fn is_episode_file(name: &str) -> bool {
    extensions::is_video(name) && extras::file_extra_type(name).is_none()
}

/// The episode files in `folder` and below (that are skipped).
fn videos_below(tree: &FolderTree, folder: &Path) -> usize {
    let mut count = 0;
    for entry in tree.resolvable(folder) {
        if entry.is_directory {
            count += videos_below(tree, &entry.path);
        } else {
            count += usize::from(is_episode_file(&entry.name()));
        }
    }
    count
}

/// The episodes in `folder` and below. A file named as another episode
/// file of its folder with ` - {name}` at the end is a version of that
/// episode (ADR 0080), not an episode of its own.
fn collect_episodes(
    tree: &FolderTree,
    folder: &Path,
    season: SeasonFolder<'_>,
    series: &mut ResolvedSeries,
) {
    let mut files = Vec::new();
    for entry in tree.resolvable(folder) {
        if entry.is_directory {
            collect_episodes(tree, &entry.path, season, series);
        } else if is_episode_file(&entry.name()) {
            files.push(entry);
        }
    }
    let names: Vec<String> = files.iter().map(|file| file.name()).collect();
    let stems: Vec<&str> = names.iter().map(|name| extensions::stem(name)).collect();
    let mains = versions::main_files(&stems);
    for (index, entry) in files.iter().enumerate() {
        if mains[index].is_some() {
            continue;
        }
        let mut versions = Vec::new();
        for (other, file) in files.iter().enumerate() {
            if mains[other] == Some(index) {
                versions.push(file.path.clone());
            }
        }
        push_episode(tree, folder, entry, versions, season, series);
    }
}

fn push_episode(
    tree: &FolderTree,
    folder: &Path,
    entry: &ScannedEntry,
    versions: Vec<PathBuf>,
    season: SeasonFolder<'_>,
    series: &mut ResolvedSeries,
) {
    let name = entry.name();
    let stem = extensions::stem(&name);
    let parsed = EpisodeFileName::from_stem(stem);
    let mut episode = ResolvedEpisode {
        path: entry.path.clone(),
        season: season.path.to_path_buf(),
        name: parsed
            .as_ref()
            .and_then(|parsed| parsed.title.clone())
            .unwrap_or_else(|| stem.to_owned()),
        parent_index_number: None,
        index_number: None,
        index_number_end: None,
        premiere_date: None,
        nfo: folder_files::existing_file(tree, folder, &entry.path.with_extension("nfo")),
        versions,
    };
    match parsed.map(|parsed| parsed.numbering) {
        Some(EpisodeNumbering::Numbered {
            season: number,
            episode: index,
            ending_episode,
        }) => {
            episode.parent_index_number = i32::try_from(number).ok();
            episode.index_number = i32::try_from(index).ok();
            episode.index_number_end = ending_episode.and_then(|end| i32::try_from(end).ok());
        }
        Some(EpisodeNumbering::AirDate(date)) => episode.premiere_date = Some(date),
        None => {}
    }
    if episode.parent_index_number.is_none() {
        episode.parent_index_number = Some(season.number);
    }
    series.episodes.push(episode);
}
