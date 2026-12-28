//! `item_metadata` and `set_item_metadata`: an `Item`'s mergeable fields
//! as `ItemMetadata`, and back.
//!
//! Not kept (no item field): the 3D format.

use std::path::Path;

use foxden_core::AudioData;
use foxden_core::BoxSetData;
use foxden_core::EpisodeData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::Person;
use foxden_core::SeriesData;

use crate::metadata::ItemLists;
use crate::metadata::ItemMetadata;
use crate::metadata::ItemNumbers;
use crate::metadata::ItemSettings;
use crate::metadata::KindFields;
use crate::metadata::NfoDates;
use crate::metadata::NfoNames;
use crate::metadata::NfoPerson;
use crate::metadata::NfoRatings;

/// The item's mergeable fields.
#[must_use]
pub fn item_metadata(item: &Item) -> ItemMetadata {
    let episode = item.episode.clone().unwrap_or_default();
    let series = item.series.clone().unwrap_or_default();
    ItemMetadata {
        names: NfoNames {
            name: Some(item.names.name.clone()),
            original_title: item.names.original_title.clone(),
            sort_name: None,
            forced_sort_name: item.names.forced_sort_name.clone(),
        },
        overview: item.overview.clone(),
        tagline: item.tagline.clone(),
        ratings: NfoRatings {
            official_rating: item.ratings.official_rating.clone(),
            custom_rating: item.ratings.custom_rating.clone(),
            community_rating: item.ratings.community_rating,
            critic_rating: item.ratings.critic_rating,
        },
        dates: NfoDates {
            date_added: Some(item.dates.date_created),
            premiere_date: item.dates.premiere_date,
            end_date: item.dates.end_date,
            production_year: item.dates.production_year,
        },
        numbers: ItemNumbers {
            index: item.index_number,
            parent_index: item.parent_index_number,
            index_end: episode.index_number_end,
            airs_before_season: episode.airs_before_season,
            airs_after_season: episode.airs_after_season,
            airs_before_episode: episode.airs_before_episode,
        },
        run_time_ticks: item.run_time_ticks,
        lists: ItemLists {
            genres: item.values.genres.clone(),
            studios: item.values.studios.clone(),
            tags: item.values.tags.clone(),
            production_locations: item.production_locations.clone(),
            trailer_urls: item
                .remote_trailers()
                .into_iter()
                .map(|trailer| trailer.url)
                .collect(),
            artists: item.values.artists.clone(),
            album_artists: item.values.album_artists.clone(),
        },
        people: item.people.iter().map(nfo_person).collect(),
        provider_ids: item.provider_ids.clone(),
        kind_fields: KindFields {
            album: item.audio.as_ref().and_then(|audio| audio.album.clone()),
            collection_name: item.collection_name().map(str::to_owned),
            display_order: series.display_order.or_else(|| {
                item.box_set
                    .as_ref()
                    .and_then(|box_set| box_set.display_order.clone())
            }),
            aspect_ratio: item.aspect_ratio.clone(),
            video_3d_format: None,
            series_status: series.status,
            air_days: series.air_days,
            air_time: series.air_time,
        },
        settings: ItemSettings {
            is_locked: item.is_locked,
            locked_fields: item.metadata.locked_fields.clone(),
            preferred_language: item.metadata.preferred_language.clone(),
            preferred_country_code: item.metadata.preferred_country_code.clone(),
        },
    }
}

fn nfo_person(person: &ItemPerson) -> NfoPerson {
    NfoPerson {
        person: Person {
            name: person.name.clone(),
            kind: person.kind,
            role: person.role.clone(),
        },
        sort_order: person.sort_order,
        image_url: person.image_url.clone(),
    }
}

/// Where people's ids come from (`person_id`).
#[derive(Debug, Clone, Copy)]
pub struct PersonIds<'a> {
    pub data_dir: &'a Path,
    /// `EnableNormalizedItemByNameIds`.
    pub path_case: PathCase,
}

/// Writes `metadata` into the item's fields. Episode fields go only to
/// episodes, series fields to series, the display order to series and
/// collections, the album to tracks and music videos, the aspect ratio to
/// videos.
pub fn set_item_metadata(item: &mut Item, metadata: &ItemMetadata, ids: &PersonIds<'_>) {
    if let Some(name) = &metadata.names.name {
        item.names.name.clone_from(name);
    }
    item.names
        .original_title
        .clone_from(&metadata.names.original_title);
    item.names
        .forced_sort_name
        .clone_from(&metadata.names.forced_sort_name);
    item.overview.clone_from(&metadata.overview);
    item.tagline.clone_from(&metadata.tagline);
    let ratings = &metadata.ratings;
    item.ratings
        .official_rating
        .clone_from(&ratings.official_rating);
    item.ratings
        .custom_rating
        .clone_from(&ratings.custom_rating);
    item.ratings.community_rating = ratings.community_rating;
    item.ratings.critic_rating = ratings.critic_rating;
    let dates = &metadata.dates;
    if let Some(added) = dates.date_added {
        item.dates.date_created = added;
    }
    item.dates.premiere_date = dates.premiere_date;
    item.dates.end_date = dates.end_date;
    item.dates.production_year = dates.production_year;
    item.index_number = metadata.numbers.index;
    item.parent_index_number = metadata.numbers.parent_index;
    item.run_time_ticks = metadata.run_time_ticks;
    set_lists(item, metadata, ids);
    item.set_remote_trailer_urls(&metadata.lists.trailer_urls);
    set_kind_fields(item, metadata);
    let settings = &metadata.settings;
    item.is_locked = settings.is_locked;
    item.metadata
        .locked_fields
        .clone_from(&settings.locked_fields);
    item.metadata
        .preferred_language
        .clone_from(&settings.preferred_language);
    item.metadata
        .preferred_country_code
        .clone_from(&settings.preferred_country_code);
}

fn set_lists(item: &mut Item, metadata: &ItemMetadata, ids: &PersonIds<'_>) {
    let lists = &metadata.lists;
    item.values.genres.clone_from(&lists.genres);
    item.values.studios.clone_from(&lists.studios);
    item.values.tags.clone_from(&lists.tags);
    item.values.artists.clone_from(&lists.artists);
    item.values.album_artists.clone_from(&lists.album_artists);
    item.production_locations
        .clone_from(&lists.production_locations);
    item.provider_ids = metadata.provider_ids.clone();
    item.people = metadata
        .people
        .iter()
        .map(|credit| ItemPerson {
            id: foxden_core::person_id(&credit.person.name, ids.data_dir, ids.path_case),
            name: credit.person.name.clone(),
            kind: credit.person.kind,
            role: credit.person.role.clone(),
            sort_order: credit.sort_order,
            image_url: credit.image_url.clone(),
        })
        .collect();
}

fn set_kind_fields(item: &mut Item, metadata: &ItemMetadata) {
    let numbers = &metadata.numbers;
    let fields = &metadata.kind_fields;
    match item.kind {
        ItemKind::Episode => {
            item.episode = Some(EpisodeData {
                index_number_end: numbers.index_end,
                airs_before_season: numbers.airs_before_season,
                airs_after_season: numbers.airs_after_season,
                airs_before_episode: numbers.airs_before_episode,
            });
        }
        ItemKind::Series => {
            item.series = Some(SeriesData {
                status: fields.series_status,
                air_days: fields.air_days.clone(),
                air_time: fields.air_time.clone(),
                display_order: fields.display_order.clone(),
            });
        }
        ItemKind::BoxSet => {
            item.box_set = Some(BoxSetData {
                display_order: fields.display_order.clone(),
            });
        }
        ItemKind::Movie => item.set_collection_name(fields.collection_name.as_deref()),
        // A music video's album (NFO `<album>`, its tags) is kept where a
        // track's is; without this it was read and dropped.
        ItemKind::MusicVideo if fields.album.is_some() => {
            item.audio.get_or_insert_with(AudioData::default);
        }
        _ => {}
    }
    if let Some(audio) = &mut item.audio {
        audio.album.clone_from(&fields.album);
    }
    if item.kind.is_video() {
        item.aspect_ratio.clone_from(&fields.aspect_ratio);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_core::PathCase;

    use super::PersonIds;

    #[test]
    fn a_music_videos_album_is_kept() {
        let ids = PersonIds {
            data_dir: Path::new("/data"),
            path_case: PathCase::Sensitive,
        };
        let id = ItemId::from_uuid(uuid::Uuid::from_u128(1));
        let mut video = Item::new(id, ItemKind::MusicVideo, "Song");
        let mut metadata = super::item_metadata(&video);
        metadata.kind_fields.album = Some("Album".to_owned());
        super::set_item_metadata(&mut video, &metadata, &ids);
        assert_eq!(
            video
                .audio
                .as_ref()
                .and_then(|audio| audio.album.as_deref()),
            Some("Album"),
            "the album the NFO or tags gave"
        );
        let mut movie = Item::new(id, ItemKind::Movie, "Heat");
        super::set_item_metadata(&mut movie, &metadata, &ids);
        assert_eq!(movie.audio, None, "movies have no album");
    }

    #[test]
    fn aspect_ratios_go_to_videos_and_display_orders_to_collections() {
        let ids = PersonIds {
            data_dir: Path::new("/data"),
            path_case: PathCase::Sensitive,
        };
        let id = ItemId::from_uuid(uuid::Uuid::from_u128(1));
        let mut movie = Item::new(id, ItemKind::Movie, "Heat");
        let mut metadata = super::item_metadata(&movie);
        metadata.kind_fields.aspect_ratio = Some("2.39:1".to_owned());
        super::set_item_metadata(&mut movie, &metadata, &ids);
        assert_eq!(movie.aspect_ratio.as_deref(), Some("2.39:1"), "a video's");
        let mut folder = Item::new(id, ItemKind::Folder, "Heat");
        super::set_item_metadata(&mut folder, &metadata, &ids);
        assert_eq!(folder.aspect_ratio, None, "only videos have one");

        let mut collection = Item::new(id, ItemKind::BoxSet, "Heists");
        let mut metadata = super::item_metadata(&collection);
        assert_eq!(
            metadata.kind_fields.display_order.as_deref(),
            Some("PremiereDate"),
            "a new collection's default"
        );
        metadata.kind_fields.display_order = Some("SortName".to_owned());
        super::set_item_metadata(&mut collection, &metadata, &ids);
        assert_eq!(
            collection
                .box_set
                .as_ref()
                .and_then(|box_set| box_set.display_order.as_deref()),
            Some("SortName"),
            "kept with the collection"
        );
        assert_eq!(collection.series, None, "not a series");
    }
}
