//! `Item`: a library item as stored (migration 0002/0003 and ADR 0004).

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;

use crate::ExtraType;
use crate::HiddenImage;
use crate::ItemId;
use crate::ItemImage;
use crate::ItemKind;
use crate::ItemPerson;
use crate::MediaType;
use crate::MetadataField;
use crate::ProviderIds;
use crate::SeriesStatus;
use crate::TransportStreamTimestamp;

/// `data`'s key for a movie's collection name.
const COLLECTION_NAME: &str = "TmdbCollectionName";
/// `data`'s key for trailers on the web (Jellyfin's `RemoteTrailers`, a
/// list of `{"Url": …, "Name": …}`).
const REMOTE_TRAILERS: &str = "RemoteTrailers";

/// A trailer on the web (`MediaUrl`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrailer {
    pub url: String,
    pub name: Option<String>,
}

/// Links from an item to other items.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemLinks {
    /// The folder the item is in.
    pub parent_id: Option<ItemId>,
    /// The library (`CollectionFolder`) the item belongs to.
    pub top_parent_id: Option<ItemId>,
    /// For extras, the item they belong to.
    pub owner_id: Option<ItemId>,
    /// For seasons and episodes, their series.
    pub series_id: Option<ItemId>,
    /// For episodes, their season.
    pub season_id: Option<ItemId>,
}

/// Names and titles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemNames {
    pub name: String,
    pub original_title: Option<String>,
    /// The name used for sorting (derived unless `forced_sort_name` is set).
    pub sort_name: String,
    /// A sort name set by the user or the NFO.
    pub forced_sort_name: Option<String>,
}

/// Ratings and parental ratings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemRatings {
    pub official_rating: Option<String>,
    pub custom_rating: Option<String>,
    pub community_rating: Option<f32>,
    pub critic_rating: Option<f32>,
    pub inherited_parental_rating_value: Option<i32>,
    pub inherited_parental_rating_sub_value: Option<i32>,
    pub unrated_type: Option<String>,
}

/// Release and bookkeeping dates.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemDates {
    pub premiere_date: Option<DateTime<Utc>>,
    pub production_year: Option<i32>,
    /// Live TV programs: start; series: first aired.
    pub start_date: Option<DateTime<Utc>>,
    /// Live TV programs: end; series: last aired.
    pub end_date: Option<DateTime<Utc>>,
    pub date_created: DateTime<Utc>,
    pub date_modified: DateTime<Utc>,
    pub date_last_refreshed: Option<DateTime<Utc>>,
    pub date_last_saved: Option<DateTime<Utc>>,
    /// Folders: when media was last added below them.
    pub date_last_media_added: Option<DateTime<Utc>>,
}

/// Metadata settings of an item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetadataSettings {
    pub preferred_language: Option<String>,
    pub preferred_country_code: Option<String>,
    /// Fields a refresh must not overwrite.
    pub locked_fields: Vec<MetadataField>,
}

/// Episode data (`episodes` table).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeData {
    /// Last episode of a multi-episode file.
    pub index_number_end: Option<i32>,
    pub airs_before_season: Option<i32>,
    pub airs_after_season: Option<i32>,
    pub airs_before_episode: Option<i32>,
}

/// Series data (`series` table).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesData {
    pub status: Option<SeriesStatus>,
    /// Day names (`Monday`, ...).
    pub air_days: Vec<String>,
    pub air_time: Option<String>,
    pub display_order: Option<String>,
}

/// Collection data (`box_sets` table).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxSetData {
    /// How the collection's items are listed: an `ItemSortBy` name, or
    /// `Default` for the order they were added in.
    pub display_order: Option<String>,
}

impl BoxSetData {
    /// Jellyfin's `BoxSet` default: by premiere date.
    pub const DEFAULT_DISPLAY_ORDER: &str = "PremiereDate";
}

/// Audio track and album data (`audio_items` table).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioData {
    pub album: Option<String>,
    /// The `REPLAYGAIN_TRACK_GAIN` tag, in dB.
    pub normalization_gain: Option<f32>,
    /// Whether a lyrics stream is stored for the track (`HasLyrics`): read
    /// from its media streams, not saved with the item.
    pub has_lyrics: bool,
}

/// Facts about the file behind an item (`item_files` table).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileData {
    pub size: Option<i64>,
    pub file_modified: Option<DateTime<Utc>>,
    pub container: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub total_bitrate: Option<i32>,
    /// The highest bitrate over a few seconds, as probing measured it
    /// (ADR 0019).
    pub peak_bitrate: Option<i32>,
    /// Whether probing found a subtitle stream.
    pub has_subtitles: bool,
    /// The MPEG-TS timestamp kind probing found.
    pub timestamp: Option<TransportStreamTimestamp>,
    /// The sidecar files matched to a video when it was probed (external
    /// subtitles, then external audio; Jellyfin's `SubtitleFiles` and
    /// `AudioFiles`): another set on a scan probes it again.
    pub sidecar_files: Vec<String>,
    /// Sidecar files in the media folder an administrator deleted through
    /// the API (ADR 0023): the files stay, scans leave them out.
    pub hidden_sidecars: Vec<String>,
}

/// Names linked to an item (Jellyfin `ItemValues`), in list order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemValues {
    pub genres: Vec<String>,
    pub studios: Vec<String>,
    pub tags: Vec<String>,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
}

/// A library item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: ItemId,
    pub kind: ItemKind,
    pub links: ItemLinks,
    pub names: ItemNames,
    pub is_folder: bool,
    /// A placeholder with no file (e.g. a missing episode).
    pub is_virtual: bool,
    /// Metadata refreshes leave the item alone.
    pub is_locked: bool,
    pub media_type: Option<MediaType>,
    pub extra_type: Option<ExtraType>,
    pub path: Option<String>,
    /// Groups items that are one title (series key for seasons/episodes).
    pub presentation_unique_key: Option<String>,
    pub series_presentation_unique_key: Option<String>,
    /// Key of the item's user data (provider-based when known, else the id).
    pub user_data_key: String,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    /// Videos: the aspect ratio the NFO or an edit gives (free text such
    /// as `2.35:1`), not the streams' own.
    pub aspect_ratio: Option<String>,
    pub ratings: ItemRatings,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub dates: ItemDates,
    pub production_locations: Vec<String>,
    pub metadata: MetadataSettings,
    /// Rarely used provider fields.
    pub data: Option<Value>,
    pub episode: Option<EpisodeData>,
    pub series: Option<SeriesData>,
    pub box_set: Option<BoxSetData>,
    pub audio: Option<AudioData>,
    /// The measured integrated loudness of a track or album, in LUFS
    /// (`item_loudness`): read with the item, but written only by the
    /// normalization task and the importer, never by a save; the
    /// database drops it when what it measured changes.
    pub lufs: Option<f32>,
    pub file: Option<FileData>,
    /// `Tmdb`, `Imdb`, `Tvdb`, ... (`item_provider_ids`).
    pub provider_ids: ProviderIds,
    pub values: ItemValues,
    pub people: Vec<ItemPerson>,
    /// Image files, in order within each kind (`item_images`).
    pub images: Vec<ItemImage>,
    /// Library artwork deleted through the API, left out by scans.
    pub hidden_images: Vec<HiddenImage>,
}

impl Item {
    /// A movie's collection (NFO `<set>`), kept in `data` as Jellyfin
    /// keeps `TmdbCollectionName` in its Data column.
    #[must_use]
    pub fn collection_name(&self) -> Option<&str> {
        self.data
            .as_ref()?
            .get(COLLECTION_NAME)?
            .as_str()
            .filter(|name| !name.is_empty())
    }

    /// Sets or clears the collection name in `data` (`data` becomes none
    /// when nothing else is in it).
    pub fn set_collection_name(&mut self, name: Option<&str>) {
        self.set_data_field(
            COLLECTION_NAME,
            name.filter(|name| !name.is_empty()).map(Value::from),
        );
    }

    /// The item's trailers on the web (NFO `<trailer>`, or imported from
    /// Jellyfin), kept in `data` as Jellyfin keeps them.
    #[must_use]
    pub fn remote_trailers(&self) -> Vec<RemoteTrailer> {
        let Some(list) = self
            .data
            .as_ref()
            .and_then(|data| data.get(REMOTE_TRAILERS))
            .and_then(Value::as_array)
        else {
            return Vec::new();
        };
        let mut trailers = Vec::new();
        for entry in list {
            if let Some(url) = entry.get("Url").and_then(Value::as_str) {
                trailers.push(RemoteTrailer {
                    url: url.to_owned(),
                    name: entry.get("Name").and_then(Value::as_str).map(str::to_owned),
                });
            }
        }
        trailers
    }

    /// Sets the trailers on the web to `urls`. A list with the same
    /// addresses is left as it is, names included.
    pub fn set_remote_trailer_urls(&mut self, urls: &[String]) {
        let current: Vec<String> = self
            .remote_trailers()
            .into_iter()
            .map(|trailer| trailer.url)
            .collect();
        if current == urls {
            return;
        }
        let list: Vec<Value> = urls
            .iter()
            .map(|url| serde_json::json!({ "Url": url }))
            .collect();
        self.set_data_field(
            REMOTE_TRAILERS,
            (!list.is_empty()).then_some(Value::Array(list)),
        );
    }

    /// Sets or removes one field of `data` (`data` becomes none when
    /// nothing else is in it).
    fn set_data_field(&mut self, key: &str, value: Option<Value>) {
        let mut data = match self.data.take() {
            Some(Value::Object(fields)) => fields,
            _ => serde_json::Map::new(),
        };
        match value {
            Some(value) => {
                data.insert(key.to_owned(), value);
            }
            None => {
                data.remove(key);
            }
        }
        self.data = (!data.is_empty()).then_some(Value::Object(data));
    }

    /// Whether the item is another version of the item that owns it
    /// (ADR 0080): owned, and no extra. Its file is one of the owner's
    /// media sources; its metadata, images and user data are the owner's.
    #[must_use]
    pub const fn is_version(&self) -> bool {
        self.links.owner_id.is_some() && self.extra_type.is_none()
    }

    /// Whether the item can be played to completion
    /// (`SupportsPlayedStatus`): videos, audio, books and most folders;
    /// playlists only of videos.
    #[must_use]
    pub fn supports_played_status(&self) -> bool {
        match self.kind {
            ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::Video
            | ItemKind::MusicVideo
            | ItemKind::Trailer
            | ItemKind::Audio
            | ItemKind::AudioBook
            | ItemKind::Book => true,
            ItemKind::Playlist => self.media_type == Some(MediaType::Video),
            ItemKind::AggregateFolder
            | ItemKind::CollectionFolder
            | ItemKind::UserRootFolder
            | ItemKind::MusicAlbum
            | ItemKind::MusicArtist
            | ItemKind::PhotoAlbum
            | ItemKind::UserView => false,
            _ => self.is_folder,
        }
    }

    /// Whether a playback position is kept (`SupportsPositionTicksResume`):
    /// videos other than samples, theme videos and trailer extras; audio
    /// books and books.
    #[must_use]
    pub fn supports_position_resume(&self) -> bool {
        match self.kind {
            ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::Video
            | ItemKind::MusicVideo
            | ItemKind::Trailer => !matches!(
                self.extra_type,
                Some(ExtraType::Sample | ExtraType::ThemeVideo | ExtraType::Trailer)
            ),
            ItemKind::AudioBook | ItemKind::Book => true,
            _ => false,
        }
    }

    /// A new item with the given id, kind and name, created now, and every
    /// other field empty. The sort name starts as the name; the user data
    /// key as the id; a collection's display order as Jellyfin's default.
    #[must_use]
    pub fn new(id: ItemId, kind: ItemKind, name: &str) -> Self {
        let now = Utc::now();
        Self {
            id,
            kind,
            links: ItemLinks::default(),
            names: ItemNames {
                name: name.to_owned(),
                sort_name: name.to_owned(),
                ..ItemNames::default()
            },
            is_folder: false,
            is_virtual: false,
            is_locked: false,
            media_type: None,
            extra_type: None,
            path: None,
            presentation_unique_key: None,
            series_presentation_unique_key: None,
            user_data_key: id.to_string(),
            overview: None,
            tagline: None,
            aspect_ratio: None,
            ratings: ItemRatings::default(),
            index_number: None,
            parent_index_number: None,
            run_time_ticks: None,
            dates: ItemDates {
                premiere_date: None,
                production_year: None,
                start_date: None,
                end_date: None,
                date_created: now,
                date_modified: now,
                date_last_refreshed: None,
                date_last_saved: None,
                date_last_media_added: None,
            },
            production_locations: Vec::new(),
            metadata: MetadataSettings::default(),
            data: None,
            episode: None,
            series: None,
            box_set: (kind == ItemKind::BoxSet).then(|| BoxSetData {
                display_order: Some(BoxSetData::DEFAULT_DISPLAY_ORDER.to_owned()),
            }),
            audio: None,
            lufs: None,
            file: None,
            provider_ids: ProviderIds::default(),
            values: ItemValues::default(),
            people: Vec::new(),
            images: Vec::new(),
            hidden_images: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_collection_name_lives_beside_other_data() {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::nil()), ItemKind::Movie, "A");
        item.set_collection_name(Some("Saga"));
        assert_eq!(item.collection_name(), Some("Saga"));
        item.data = Some(json!({ "RemoteTrailers": [1], "TmdbCollectionName": "Saga" }));
        item.set_collection_name(None);
        assert_eq!(
            item.data,
            Some(json!({ "RemoteTrailers": [1] })),
            "others kept"
        );
        item.data = None;
        item.set_collection_name(Some(""));
        assert_eq!(item.data, None, "nothing stored for an empty name");
    }

    #[test]
    fn remote_trailers_live_beside_other_data() {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::nil()), ItemKind::Movie, "A");
        item.data = Some(json!({
            "RemoteTrailers": [{ "Url": "https://a.example/1", "Name": "Teaser" }],
            "TmdbCollectionName": "Saga",
        }));
        let urls = ["https://a.example/1".to_owned()];
        item.set_remote_trailer_urls(&urls);
        assert_eq!(
            item.remote_trailers(),
            [RemoteTrailer {
                url: urls[0].clone(),
                name: Some("Teaser".to_owned()),
            }],
            "the same addresses keep their names"
        );
        item.set_remote_trailer_urls(&["https://a.example/2".to_owned()]);
        assert_eq!(
            item.data,
            Some(json!({
                "RemoteTrailers": [{ "Url": "https://a.example/2" }],
                "TmdbCollectionName": "Saga",
            }))
        );
        item.set_remote_trailer_urls(&[]);
        assert_eq!(item.data, Some(json!({ "TmdbCollectionName": "Saga" })));
    }
}
