//! `assign_keys`: sort names, user data keys and presentation keys of a
//! built set of items (series first, since seasons and episodes derive
//! theirs from the series'). Run again after metadata changes names,
//! numbers or ids.

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::SeriesGrouping;
use foxden_core::SongKey;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_core::VideoExtra;

use crate::build::BuildContext;
use crate::build::ScannedItem;

/// A series' keys, for its seasons and episodes.
struct SeriesKeys {
    user_data: Vec<String>,
    presentation: String,
}

/// An item's user data keys (the first is stored) and presentation key.
struct ItemKeys {
    user_data: Vec<String>,
    presentation: String,
}

impl ItemKeys {
    fn from_pair((user_data, presentation): (Vec<String>, String)) -> Self {
        Self {
            user_data,
            presentation,
        }
    }
}

/// A language unless it is empty (Jellyfin's `IsNullOrEmpty` checks).
fn set_language(language: Option<&str>) -> Option<&str> {
    language.filter(|language| !language.is_empty())
}

/// Sets every item's sort name, user data key and presentation keys.
pub fn assign_keys(items: &mut [ScannedItem], context: &BuildContext<'_>) {
    let library_ids = [context.library.id];
    let options = &context.library.options;
    // The library's language, else the server's (a series' own comes
    // first; its parents are library folders, which set none).
    let fallback_language = set_language(options.preferred_metadata_language.as_deref())
        .or(set_language(Some(context.metadata_language)));
    let mut series: HashMap<ItemId, SeriesKeys> = HashMap::new();
    for scanned in items
        .iter()
        .filter(|scanned| scanned.item.kind == ItemKind::Series)
    {
        // `GetPreferredMetadataLanguage`.
        let grouping = SeriesGrouping {
            enabled: options.enable_automatic_series_grouping,
            preferred_language: set_language(scanned.item.metadata.preferred_language.as_deref())
                .or(fallback_language),
            library_ids: &library_ids,
        };
        let id = scanned.item.id;
        let user_data = foxden_core::series_user_data_keys(id, &scanned.item.provider_ids);
        let presentation = foxden_core::series_presentation_key(id, &user_data, &grouping);
        series.insert(
            id,
            SeriesKeys {
                user_data,
                presentation,
            },
        );
    }
    let sort = context.sort;
    let sort_options = SortOptions {
        remove_words: &sort.remove_words,
        remove_characters: &sort.remove_characters,
        replace_characters: &sort.replace_characters,
    };
    for scanned in items.iter_mut() {
        let item = &scanned.item;
        let input = SortInput {
            kind: item.kind,
            name: &item.names.name,
            forced: item.names.forced_sort_name.as_deref(),
            parent_index_number: item.parent_index_number,
            index_number: item.index_number,
        };
        let sort_name = foxden_core::sort_name(&input, &sort_options);
        let parent_series = item.links.series_id.and_then(|id| series.get(&id));
        let own_or_parent = if item.kind == ItemKind::Series {
            series.get(&item.id)
        } else {
            parent_series
        };
        let ItemKeys {
            user_data,
            presentation,
        } = keys(&scanned.item, own_or_parent);
        let item = &mut scanned.item;
        item.names.sort_name = sort_name;
        item.user_data_key = user_data.into_iter().next().unwrap_or_default();
        item.presentation_unique_key = Some(presentation);
        item.series_presentation_unique_key = parent_series.map(|keys| keys.presentation.clone());
    }
}

/// Sets every item's user data key as `assign_keys` does (series
/// first, since seasons and episodes derive theirs), leaving names and
/// presentation keys as they are: for items that come with their own,
/// such as an imported installation's.
pub fn assign_user_data_keys(items: &mut [Item]) {
    let mut series: HashMap<ItemId, SeriesKeys> = HashMap::new();
    for item in items.iter() {
        if item.kind != ItemKind::Series {
            continue;
        }
        series.insert(
            item.id,
            SeriesKeys {
                user_data: foxden_core::series_user_data_keys(item.id, &item.provider_ids),
                presentation: item.presentation_unique_key.clone().unwrap_or_default(),
            },
        );
    }
    for item in items.iter_mut() {
        let own_or_parent = if item.kind == ItemKind::Series {
            series.get(&item.id)
        } else {
            item.links.series_id.and_then(|id| series.get(&id))
        };
        let user_data = keys(item, own_or_parent).user_data;
        item.user_data_key = user_data.into_iter().next().unwrap_or_default();
    }
}

/// The user data keys and presentation key of one item; `series` is the
/// item's own keys for a series, else its series'.
fn keys(item: &Item, series: Option<&SeriesKeys>) -> ItemKeys {
    let id = item.id;
    let base = foxden_core::base_presentation_key(id);
    ItemKeys::from_pair(match item.kind {
        ItemKind::Movie | ItemKind::Video | ItemKind::MusicVideo => {
            let extra = item.extra_type.map(|extra_type| VideoExtra {
                extra_type,
                run_time_ticks: item.run_time_ticks,
            });
            (
                foxden_core::video_user_data_keys(id, &item.provider_ids, extra),
                base,
            )
        }
        ItemKind::Series => {
            let keys = series.map_or_else(
                || foxden_core::series_user_data_keys(id, &item.provider_ids),
                |keys| keys.user_data.clone(),
            );
            (keys, series.map_or(base, |keys| keys.presentation.clone()))
        }
        ItemKind::Season => (
            foxden_core::season_user_data_keys(
                id,
                series.map(|keys| keys.user_data.as_slice()),
                item.index_number,
            ),
            foxden_core::season_presentation_key(
                id,
                series.map(|keys| keys.presentation.as_str()),
                item.index_number,
            ),
        ),
        ItemKind::Episode => (
            foxden_core::episode_user_data_keys(
                id,
                series.map(|keys| keys.user_data.as_slice()),
                item.parent_index_number,
                item.index_number,
            ),
            base,
        ),
        ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicArtist => {
            return music_keys(item);
        }
        _ => (foxden_core::base_user_data_keys(id), base),
    })
}

/// Keys of tracks, albums and artists.
fn music_keys(item: &Item) -> ItemKeys {
    let id = item.id;
    let base = foxden_core::base_presentation_key(id);
    ItemKeys::from_pair(match item.kind {
        ItemKind::Audio => {
            let song = SongKey {
                album_artist: item.values.album_artists.first().map(String::as_str),
                album: item.audio.as_ref().and_then(|audio| audio.album.as_deref()),
                parent_index_number: item.parent_index_number,
                index_number: item.index_number,
                name: &item.names.name,
            };
            (foxden_core::audio_user_data_keys(id, &song), base)
        }
        ItemKind::MusicAlbum => (
            foxden_core::album_user_data_keys(
                id,
                item.values.album_artists.first().map(String::as_str),
                &item.names.name,
                &item.provider_ids,
            ),
            base,
        ),
        ItemKind::MusicArtist => (
            foxden_core::artist_user_data_keys(id, &item.names.name, &item.provider_ids),
            foxden_core::artist_presentation_key(&item.names.name),
        ),
        _ => (foxden_core::base_user_data_keys(id), base),
    })
}
