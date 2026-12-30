//! Folder values from their children, as Jellyfin's metadata services set
//! them (`MetadataService.UpdateMetadataFromChildren` and the per-type
//! overrides):
//! - albums: run time (the tracks' sum), premiere date and year, genres,
//!   studios, the name, artists and album artists from the tracks
//!   (`AlbumMetadataService`);
//! - artist folders: run time, genres (`ArtistMetadataService`);
//! - seasons: premiere date and year from the episodes
//!   (`SeasonMetadataService`);
//! - series: the date media was last added (`Series.SupportsDateLastMediaAdded`);
//! - collections: premiere date and year, genres, studios, rating
//!   (`BoxSetMetadataService`); playlists: run time, genres, studios,
//!   rating (`PlaylistMetadataService`), both over their linked children.
//!
//! A locked item keeps everything but its run time and date last media
//! added; a locked field keeps that field. Jellyfin applies these when a
//! folder is refreshed after a change; scans apply them every time, which
//! only differs for values edited by hand on an unlocked field
//! (docs/wire-format.md).

use std::cmp::Reverse;
use std::collections::HashMap;

use chrono::DateTime;
use chrono::Datelike;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MetadataField;
use foxden_core::MetadataProvider;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_core::localization::RatingScore;
use foxden_core::ordinal_ignore_case;

use crate::build::ScannedItem;

/// Applies the rules to the album, artist, season and series items of
/// one library's scan, from the scan's own items.
pub fn update_from_children(items: &mut [ScannedItem]) {
    let mut descendants: HashMap<ItemId, Vec<usize>> = HashMap::new();
    let mut season_episodes: HashMap<ItemId, Vec<usize>> = HashMap::new();
    for (position, scanned) in items.iter().enumerate() {
        for ancestor in &scanned.ancestors {
            descendants.entry(*ancestor).or_default().push(position);
        }
        if scanned.item.kind == ItemKind::Episode
            && let Some(season) = scanned.item.links.season_id
        {
            season_episodes.entry(season).or_default().push(position);
        }
    }
    let mut updated: Vec<(usize, Item)> = Vec::new();
    for (position, scanned) in items.iter().enumerate() {
        let folder = &scanned.item;
        let positions = match folder.kind {
            ItemKind::Season => season_episodes.get(&folder.id),
            ItemKind::MusicAlbum | ItemKind::MusicArtist | ItemKind::Series => {
                descendants.get(&folder.id)
            }
            _ => continue,
        };
        let mut children: Vec<&Item> = Vec::new();
        for child in positions.into_iter().flatten() {
            let child = &items[*child].item;
            let wanted = match folder.kind {
                ItemKind::MusicAlbum | ItemKind::MusicArtist => child.kind == ItemKind::Audio,
                _ => true,
            };
            if wanted {
                children.push(child);
            }
        }
        let mut changed = folder.clone();
        apply(&mut changed, &children);
        if changed != *folder {
            updated.push((position, changed));
        }
    }
    for (position, folder) in updated {
        items[position].item = folder;
    }
}

/// The rules for `folder`'s kind, from `children`.
fn apply(folder: &mut Item, children: &[&Item]) {
    match folder.kind {
        ItemKind::MusicAlbum => {
            set_run_time(folder, children);
            if !folder.is_locked {
                set_premiere(folder, children);
                set_genres(folder, children);
                set_studios(folder, children);
                set_album_from_songs(folder, children);
            }
        }
        ItemKind::MusicArtist => {
            set_run_time(folder, children);
            if !folder.is_locked {
                set_genres(folder, children);
            }
        }
        ItemKind::Season if !folder.is_locked => set_premiere(folder, children),
        ItemKind::Series => set_date_last_media_added(folder, children),
        _ => {}
    }
}

/// The rules for a collection or playlist from its linked `children`,
/// rated in `country`'s system.
pub fn apply_to_linked(folder: &mut Item, children: &[&Item], country: &str) {
    if folder.kind == ItemKind::Playlist {
        set_run_time(folder, children);
    }
    if folder.is_locked {
        return;
    }
    if folder.kind == ItemKind::BoxSet {
        set_premiere(folder, children);
    }
    set_genres(folder, children);
    set_studios(folder, children);
    set_rating(folder, children, country);
}

/// `UpdateCumulativeRunTimeTicks`: the sum of the files' run times.
fn set_run_time(folder: &mut Item, children: &[&Item]) {
    let mut ticks = 0;
    for child in children {
        if !child.is_folder {
            ticks += child.run_time_ticks.unwrap_or(0);
        }
    }
    folder.run_time_ticks = Some(ticks);
}

/// `UpdateDateLastMediaAdded`: when the newest real file was added. With
/// none, Jellyfin stores `DateTime.MinValue`; we leave it empty.
fn set_date_last_media_added(folder: &mut Item, children: &[&Item]) {
    folder.dates.date_last_media_added = children
        .iter()
        .filter(|child| !child.is_folder && !child.is_virtual)
        .map(|child| child.dates.date_created)
        .max();
}

/// `UpdatePremiereDate`: the earliest child premiere and its year; else
/// the earliest year, when every child has one.
fn set_premiere(folder: &mut Item, children: &[&Item]) {
    if children.is_empty() {
        return;
    }
    // Jellyfin counts a child without one as the latest possible date.
    let earliest: Option<DateTime<Utc>> = children
        .iter()
        .filter_map(|child| child.dates.premiere_date)
        .min();
    if let Some(date) = earliest {
        folder.dates.premiere_date = Some(date);
        folder.dates.production_year = Some(date.year());
        return;
    }
    let year = children
        .iter()
        .map(|child| child.dates.production_year.unwrap_or(0))
        .min()
        .unwrap_or(0);
    if year > 0 {
        folder.dates.production_year = Some(year);
    }
}

/// `UpdateGenres`: every child genre once (ignoring case), in order.
fn set_genres(folder: &mut Item, children: &[&Item]) {
    if is_field_locked(folder, MetadataField::Genres) {
        return;
    }
    let genres = distinct(children.iter().flat_map(|child| &child.values.genres));
    if !same_set(&folder.values.genres, &genres) {
        folder.values.genres = genres;
    }
}

/// `UpdateStudios`: every child studio once (ignoring case), in order.
fn set_studios(folder: &mut Item, children: &[&Item]) {
    if is_field_locked(folder, MetadataField::Studios) {
        return;
    }
    let studios = distinct(children.iter().flat_map(|child| &child.values.studios));
    if !same_set(&folder.values.studios, &studios) {
        folder.values.studios = studios;
    }
}

/// `UpdateRatingToItems`: the children's least restrictive rating, else
/// the folder's own.
fn set_rating(folder: &mut Item, children: &[&Item], country: &str) {
    if is_field_locked(folder, MetadataField::OfficialRating) {
        return;
    }
    if let Some((rating, score)) = least_restrictive_rating(children.iter().copied(), country) {
        folder.ratings.official_rating = Some(rating);
        folder.ratings.inherited_parental_rating_value = score.map(|score| score.score);
        folder.ratings.inherited_parental_rating_sub_value =
            score.and_then(|score| score.sub_score);
    }
}

/// The lowest scored official rating among `items` (unscored ratings
/// last), with its score.
pub fn least_restrictive_rating<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    country: &str,
) -> Option<(String, Option<RatingScore>)> {
    let key = |score: Option<RatingScore>| {
        score.map_or((1001, 1001), |score| {
            (score.score, score.sub_score.unwrap_or(0))
        })
    };
    let mut best: Option<(String, Option<RatingScore>)> = None;
    for item in items {
        let Some(rating) = item
            .ratings
            .official_rating
            .as_deref()
            .filter(|rating| !rating.is_empty())
        else {
            continue;
        };
        let score = foxden_core::parental_rating::score(rating, None, country);
        if best
            .as_ref()
            .is_none_or(|(_, current)| key(score) < key(*current))
        {
            best = Some((rating.to_owned(), score));
        }
    }
    best
}

/// `AlbumMetadataService`: the name from the tracks' album tag (unless
/// locked), the artists and album artists, most frequent first, ties in
/// the tracks' sort name order (Jellyfin reads children ordered so), and
/// the tracks' MusicBrainz album, release group and album artist ids.
fn set_album_from_songs(folder: &mut Item, songs: &[&Item]) {
    let mut songs = songs.to_vec();
    songs.sort_by_cached_key(|song| song_sort_name(song));
    let songs = songs.as_slice();
    if !is_field_locked(folder, MetadataField::Name)
        && let Some(name) = songs
            .iter()
            .filter_map(|song| song.audio.as_ref()?.album.as_deref())
            .find(|name| !name.is_empty())
    {
        name.clone_into(&mut folder.names.name);
    }
    folder.values.artists = by_frequency(songs.iter().flat_map(|song| &song.values.artists));
    folder.values.album_artists =
        by_frequency(songs.iter().flat_map(|song| &song.values.album_artists));
    for provider in [
        MetadataProvider::MusicBrainzAlbum,
        MetadataProvider::MusicBrainzReleaseGroup,
        MetadataProvider::MusicBrainzAlbumArtist,
    ] {
        set_provider_id_from_songs(folder, songs, provider);
    }
}

/// `SetProviderIdFromSongs`: the id most of the tracks give (tracks
/// without one counted too), when that is an id; an album's own other id
/// is replaced, one differing only in case kept.
fn set_provider_id_from_songs(folder: &mut Item, songs: &[&Item], provider: MetadataProvider) {
    // (id, count), in the tracks' order; `None` for tracks without one.
    let mut groups: Vec<(Option<&str>, usize)> = Vec::new();
    for song in songs {
        let id = song.provider_ids.get(provider.as_str());
        match groups.iter_mut().find(|(seen, _)| *seen == id) {
            Some((_, count)) => *count += 1,
            None => groups.push((id, 1)),
        }
    }
    // Stable: ties keep the tracks' order, as `OrderByDescending`.
    groups.sort_by_key(|(_, count)| Reverse(*count));
    let Some((Some(most), _)) = groups.first() else {
        return;
    };
    let same = folder
        .provider_ids
        .get(provider.as_str())
        .is_some_and(|own| ordinal_ignore_case::eq(own, most));
    if !same {
        folder.provider_ids.set(provider.as_str(), most);
    }
}

/// A track's sort name (not assigned yet while building): its disc and
/// track numbers and name, or the one it was given.
fn song_sort_name(song: &Item) -> String {
    let input = SortInput {
        kind: song.kind,
        name: &song.names.name,
        forced: song.names.forced_sort_name.as_deref(),
        parent_index_number: song.parent_index_number,
        index_number: song.index_number,
    };
    // Track sort names use no sort settings.
    let options = SortOptions {
        remove_words: &[],
        remove_characters: &[],
        replace_characters: &[],
    };
    foxden_core::sort_name(&input, &options)
}

fn is_field_locked(item: &Item, field: MetadataField) -> bool {
    item.metadata.locked_fields.contains(&field)
}

/// `values` once each, ignoring case, keeping the first spelling.
fn distinct<'a>(values: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    for value in values {
        let folded = value.to_lowercase();
        if !seen.contains(&folded) {
            seen.push(folded);
            kept.push(value.clone());
        }
    }
    kept
}

/// Whether `current` and `new` hold the same values ignoring order and
/// case (Jellyfin leaves the list alone then).
fn same_set(current: &[String], new: &[String]) -> bool {
    let fold = |values: &[String]| {
        let mut folded: Vec<String> = values.iter().map(|value| value.to_lowercase()).collect();
        folded.sort_unstable();
        folded
    };
    fold(current) == fold(new)
}

/// `values` grouped ignoring case (first spelling), most frequent first,
/// ties in first-seen order.
fn by_frequency<'a>(values: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut groups: Vec<(String, String, usize)> = Vec::new();
    for value in values {
        let folded = value.to_lowercase();
        match groups.iter_mut().find(|(key, _, _)| *key == folded) {
            Some((_, _, count)) => *count += 1,
            None => groups.push((folded, value.clone(), 1)),
        }
    }
    groups.sort_by_key(|(_, _, count)| Reverse(*count));
    groups.into_iter().map(|(_, value, _)| value).collect()
}

#[cfg(test)]
mod tests;
