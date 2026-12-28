//! `ItemMetadata`: the item fields Jellyfin's metadata merge touches, as
//! plain values, filled from the local sources (NFO files, tags).

use foxden_core::MetadataField;
use foxden_core::ProviderIds;
use foxden_core::SeriesStatus;
use foxden_core::Video3DFormat;

use crate::metadata::episode_nfo::EpisodeNfo;
use crate::metadata::movie_nfo::MovieNfo;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::nfo_data::NfoDates;
use crate::metadata::nfo_data::NfoNames;
use crate::metadata::nfo_data::NfoPerson;
use crate::metadata::nfo_data::NfoRatings;
use crate::metadata::season_nfo::SeasonNfo;
use crate::metadata::series_nfo::SeriesNfo;

/// An item's mergeable metadata.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemMetadata {
    /// `sort_name` is not merged (Jellyfin derives it).
    pub names: NfoNames,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub ratings: NfoRatings,
    /// `date_added` is the item's creation date.
    pub dates: NfoDates,
    pub numbers: ItemNumbers,
    pub run_time_ticks: Option<i64>,
    pub lists: ItemLists,
    pub people: Vec<NfoPerson>,
    pub provider_ids: ProviderIds,
    pub kind_fields: KindFields,
    pub settings: ItemSettings,
}

/// Index numbers and episode placement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemNumbers {
    pub index: Option<i32>,
    pub parent_index: Option<i32>,
    pub index_end: Option<i32>,
    pub airs_before_season: Option<i32>,
    pub airs_after_season: Option<i32>,
    pub airs_before_episode: Option<i32>,
}

/// List fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemLists {
    pub genres: Vec<String>,
    pub studios: Vec<String>,
    pub tags: Vec<String>,
    pub production_locations: Vec<String>,
    pub trailer_urls: Vec<String>,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
}

/// Fields only some item kinds have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KindFields {
    pub album: Option<String>,
    pub collection_name: Option<String>,
    /// A series' or a collection's.
    pub display_order: Option<String>,
    /// A video's (`<aspectratio>`).
    pub aspect_ratio: Option<String>,
    pub video_3d_format: Option<Video3DFormat>,
    pub series_status: Option<SeriesStatus>,
    pub air_days: Vec<String>,
    pub air_time: Option<String>,
}

/// Locks and preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemSettings {
    pub is_locked: bool,
    pub locked_fields: Vec<MetadataField>,
    pub preferred_language: Option<String>,
    pub preferred_country_code: Option<String>,
}

impl ItemMetadata {
    /// The common NFO elements as item fields.
    #[must_use]
    pub fn from_nfo(nfo: &NfoData) -> Self {
        let lists = ItemLists {
            genres: nfo.genres.clone(),
            studios: nfo.studios.clone(),
            tags: nfo.tags.clone(),
            production_locations: nfo.production_locations.clone().unwrap_or_default(),
            trailer_urls: nfo.trailer_urls.clone(),
            ..ItemLists::default()
        };
        Self {
            names: nfo.names.clone(),
            overview: nfo.overview.clone(),
            tagline: nfo.tagline.clone(),
            ratings: nfo.ratings.clone(),
            dates: nfo.dates.clone(),
            run_time_ticks: nfo.run_time_ticks,
            lists,
            people: nfo.people.clone(),
            provider_ids: nfo.provider_ids.clone(),
            kind_fields: KindFields {
                display_order: nfo.display_order.clone(),
                aspect_ratio: nfo.aspect_ratio.clone(),
                ..KindFields::default()
            },
            settings: ItemSettings {
                is_locked: nfo.is_locked.unwrap_or(false),
                locked_fields: nfo.locked_fields.clone().unwrap_or_default(),
                preferred_language: nfo.preferred_language.clone(),
                preferred_country_code: nfo.country_code.clone(),
            },
            ..Self::default()
        }
    }

    /// A `tvshow.nfo`.
    #[must_use]
    pub fn from_series(series: &SeriesNfo) -> Self {
        let mut metadata = Self::from_nfo(&series.common);
        metadata.kind_fields.series_status = series.status;
        metadata.kind_fields.air_days = series.air_days.clone().unwrap_or_default();
        metadata.kind_fields.air_time.clone_from(&series.air_time);
        metadata
    }

    /// A `season.nfo`: the season number is the index.
    #[must_use]
    pub fn from_season(season: &SeasonNfo) -> Self {
        let mut metadata = Self::from_nfo(&season.common);
        metadata.numbers.index = season.season_number;
        metadata
    }

    /// An episode NFO.
    #[must_use]
    pub fn from_episode(episode: &EpisodeNfo) -> Self {
        let mut metadata = Self::from_nfo(&episode.common);
        let numbers = &episode.numbers;
        metadata.numbers = ItemNumbers {
            index: numbers.episode,
            parent_index: numbers.season,
            index_end: numbers.episode_end,
            airs_before_season: numbers.airs_before_season,
            airs_after_season: numbers.airs_after_season,
            airs_before_episode: numbers.airs_before_episode,
        };
        metadata
    }

    /// A movie or music video NFO.
    #[must_use]
    pub fn from_movie(movie: &MovieNfo) -> Self {
        let mut metadata = Self::from_nfo(&movie.common);
        if let Some(collection) = &movie.collection {
            metadata
                .kind_fields
                .collection_name
                .clone_from(&collection.name);
            if let Some(id) = &collection.tmdb_id {
                metadata.provider_ids.set("TmdbCollection", id);
            }
        }
        metadata.lists.artists.clone_from(&movie.artists);
        metadata.kind_fields.album.clone_from(&movie.album);
        metadata
    }
}
