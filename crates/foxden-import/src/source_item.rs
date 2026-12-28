//! `SourceItem`: a `BaseItems` row as Jellyfin 10.11 stores it, and its
//! conversion into an `Item` without the side tables.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::BoxSetData;
use foxden_core::EpisodeData;
use foxden_core::ExtraType;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::SeriesData;
use foxden_core::SeriesStatus;
use foxden_core::TransportStreamTimestamp;
use rusqlite::Row;
use serde_json::Value;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::path_map::PathMap;
use crate::source_values;

/// `ExtraType` by stored integer.
const EXTRA_TYPES: &[&str] = &[
    "Unknown",
    "Clip",
    "Trailer",
    "BehindTheScenes",
    "DeletedScene",
    "Interview",
    "Scene",
    "Sample",
    "ThemeSong",
    "ThemeVideo",
    "Featurette",
    "Short",
];

/// `DayOfWeek` by number, for air days stored as numbers.
const DAYS_OF_WEEK: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Jellyfin's separator in list columns (`Genres`, `Studios`, ...).
const LIST_SEPARATOR: char = '|';

/// A `BaseItems` row.
pub(crate) struct SourceItem {
    pub id: String,
    pub type_name: String,
    pub data: Option<String>,
    pub parent_id: Option<String>,
    pub top_parent_id: Option<String>,
    pub owner_id: Option<String>,
    pub series_id: Option<String>,
    pub season_id: Option<String>,
    pub name: Option<String>,
    original_title: Option<String>,
    sort_name: Option<String>,
    forced_sort_name: Option<String>,
    is_folder: bool,
    is_virtual: bool,
    is_locked: bool,
    media_type: Option<String>,
    extra_type: Option<i64>,
    path: Option<String>,
    presentation_unique_key: Option<String>,
    series_presentation_unique_key: Option<String>,
    overview: Option<String>,
    tagline: Option<String>,
    official_rating: Option<String>,
    custom_rating: Option<String>,
    community_rating: Option<f64>,
    critic_rating: Option<f64>,
    inherited_parental_rating_value: Option<i64>,
    inherited_parental_rating_sub_value: Option<i64>,
    unrated_type: Option<String>,
    premiere_date: Option<String>,
    production_year: Option<i64>,
    start_date: Option<String>,
    end_date: Option<String>,
    date_created: Option<String>,
    date_modified: Option<String>,
    date_last_refreshed: Option<String>,
    date_last_saved: Option<String>,
    date_last_media_added: Option<String>,
    index_number: Option<i64>,
    parent_index_number: Option<i64>,
    run_time_ticks: Option<i64>,
    preferred_metadata_language: Option<String>,
    preferred_metadata_country_code: Option<String>,
    production_locations: Option<String>,
    genres: Option<String>,
    studios: Option<String>,
    tags: Option<String>,
    artists: Option<String>,
    album_artists: Option<String>,
    album: Option<String>,
    lufs: Option<f64>,
    normalization_gain: Option<f64>,
    size: Option<i64>,
    width: Option<i64>,
    height: Option<i64>,
    total_bitrate: Option<i64>,
}

impl SourceItem {
    /// Reads a row of `SELECT * FROM BaseItems`.
    pub(crate) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("Id")?,
            type_name: row.get("Type")?,
            data: row.get("Data")?,
            parent_id: row.get("ParentId")?,
            top_parent_id: row.get("TopParentId")?,
            owner_id: row.get("OwnerId")?,
            series_id: row.get("SeriesId")?,
            season_id: row.get("SeasonId")?,
            name: row.get("Name")?,
            original_title: row.get("OriginalTitle")?,
            sort_name: row.get("SortName")?,
            forced_sort_name: row.get("ForcedSortName")?,
            is_folder: row.get("IsFolder")?,
            is_virtual: row.get("IsVirtualItem")?,
            is_locked: row.get("IsLocked")?,
            media_type: row.get("MediaType")?,
            extra_type: row.get("ExtraType")?,
            path: row.get("Path")?,
            presentation_unique_key: row.get("PresentationUniqueKey")?,
            series_presentation_unique_key: row.get("SeriesPresentationUniqueKey")?,
            overview: row.get("Overview")?,
            tagline: row.get("Tagline")?,
            official_rating: row.get("OfficialRating")?,
            custom_rating: row.get("CustomRating")?,
            community_rating: row.get("CommunityRating")?,
            critic_rating: row.get("CriticRating")?,
            inherited_parental_rating_value: row.get("InheritedParentalRatingValue")?,
            inherited_parental_rating_sub_value: row.get("InheritedParentalRatingSubValue")?,
            unrated_type: row.get("UnratedType")?,
            premiere_date: row.get("PremiereDate")?,
            production_year: row.get("ProductionYear")?,
            start_date: row.get("StartDate")?,
            end_date: row.get("EndDate")?,
            date_created: row.get("DateCreated")?,
            date_modified: row.get("DateModified")?,
            date_last_refreshed: row.get("DateLastRefreshed")?,
            date_last_saved: row.get("DateLastSaved")?,
            date_last_media_added: row.get("DateLastMediaAdded")?,
            index_number: row.get("IndexNumber")?,
            parent_index_number: row.get("ParentIndexNumber")?,
            run_time_ticks: row.get("RunTimeTicks")?,
            preferred_metadata_language: row.get("PreferredMetadataLanguage")?,
            preferred_metadata_country_code: row.get("PreferredMetadataCountryCode")?,
            production_locations: row.get("ProductionLocations")?,
            genres: row.get("Genres")?,
            studios: row.get("Studios")?,
            tags: row.get("Tags")?,
            artists: row.get("Artists")?,
            album_artists: row.get("AlbumArtists")?,
            album: row.get("Album")?,
            lufs: row.get("LUFS")?,
            normalization_gain: row.get("NormalizationGain")?,
            size: row.get("Size")?,
            width: row.get("Width")?,
            height: row.get("Height")?,
            total_bitrate: row.get("TotalBitrate")?,
        })
    }

    /// The item's own columns as an `Item` of `kind` (links, people,
    /// provider ids and locked fields are the caller's), its path mapped
    /// through `target`.
    ///
    /// # Errors
    /// A value is not as Jellyfin stores it.
    pub(crate) fn to_item(&self, kind: ItemKind, target: &PathMap) -> Result<Item, ImportError> {
        let id = ItemId::from_uuid(source_values::guid(&self.id)?);
        let mut item = Item::new(id, kind, self.name.as_deref().unwrap_or_default());
        let data = self.data_json()?;
        item.names.original_title.clone_from(&self.original_title);
        item.names.sort_name = self.sort_name.clone().unwrap_or_default();
        item.names
            .forced_sort_name
            .clone_from(&self.forced_sort_name);
        item.is_folder = self.is_folder;
        item.is_virtual = self.is_virtual;
        item.is_locked = self.is_locked;
        // Jellyfin stores `Unknown` where a scan here stores none.
        item.media_type = self
            .media_type
            .as_deref()
            .and_then(|name| name.parse::<MediaType>().ok())
            .filter(|media_type| *media_type != MediaType::Unknown);
        item.extra_type = self.extra_type()?;
        item.path = self
            .path
            .as_deref()
            .map(|path| target.map(path).to_string_lossy().into_owned());
        item.presentation_unique_key
            .clone_from(&self.presentation_unique_key);
        item.series_presentation_unique_key
            .clone_from(&self.series_presentation_unique_key);
        item.overview.clone_from(&self.overview);
        item.tagline.clone_from(&self.tagline);
        item.index_number = source_values::narrow(self.index_number);
        item.parent_index_number = source_values::narrow(self.parent_index_number);
        item.run_time_ticks = self.run_time_ticks;
        item.production_locations = list(self.production_locations.as_deref());
        item.metadata
            .preferred_language
            .clone_from(&self.preferred_metadata_language);
        item.metadata
            .preferred_country_code
            .clone_from(&self.preferred_metadata_country_code);
        item.data = remote_trailers(data.as_ref());
        if kind == ItemKind::Movie {
            let collection = data
                .as_ref()
                .and_then(|data| data.get("TmdbCollectionName"))
                .and_then(Value::as_str);
            item.set_collection_name(collection);
        }
        self.set_ratings(&mut item);
        self.set_dates(&mut item)?;
        self.set_values(&mut item);
        self.set_kind_data(&mut item, data.as_ref(), target);
        Ok(item)
    }

    /// The path as stored (virtual prefixes and Jellyfin's folders).
    pub(crate) fn stored_path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// The stored links.
    ///
    /// # Errors
    /// A link is not a GUID.
    pub(crate) fn links(&self) -> Result<SourceLinks, ImportError> {
        let link = |text: Option<&str>| text.map(source_values::guid).transpose();
        Ok(SourceLinks {
            parent: link(self.parent_id.as_deref())?,
            top_parent: link(self.top_parent_id.as_deref())?,
            owner: link(self.owner_id.as_deref())?,
            series: link(self.series_id.as_deref())?,
            season: link(self.season_id.as_deref())?,
        })
    }

    fn data_json(&self) -> Result<Option<Value>, ImportError> {
        let Some(text) = self.data.as_deref() else {
            return Ok(None);
        };
        serde_json::from_str(text).map(Some).map_err(|error| {
            ImportError::Unsupported(format!("item {}'s Data is not JSON: {error}", self.id))
        })
    }

    fn extra_type(&self) -> Result<Option<ExtraType>, ImportError> {
        let Some(value) = self.extra_type else {
            return Ok(None);
        };
        let name = source_values::enum_name("ExtraType", EXTRA_TYPES, value)?;
        Ok(name.parse::<ExtraType>().ok())
    }

    fn set_ratings(&self, item: &mut Item) {
        let ratings = &mut item.ratings;
        ratings.official_rating.clone_from(&self.official_rating);
        ratings.custom_rating.clone_from(&self.custom_rating);
        ratings.community_rating = source_values::narrow_float(self.community_rating);
        ratings.critic_rating = source_values::narrow_float(self.critic_rating);
        ratings.inherited_parental_rating_value =
            source_values::narrow(self.inherited_parental_rating_value);
        ratings.inherited_parental_rating_sub_value =
            source_values::narrow(self.inherited_parental_rating_sub_value);
        ratings.unrated_type.clone_from(&self.unrated_type);
    }

    fn set_dates(&self, item: &mut Item) -> Result<(), ImportError> {
        let time = source_values::optional_time;
        let dates = &mut item.dates;
        dates.premiere_date = time(self.premiere_date.as_deref())?;
        dates.production_year = source_values::narrow(self.production_year);
        dates.start_date = time(self.start_date.as_deref())?;
        dates.end_date = time(self.end_date.as_deref())?;
        let modified = time(self.date_modified.as_deref())?;
        let created = time(self.date_created.as_deref())?;
        dates.date_created = created.or(modified).unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
        dates.date_modified = modified.unwrap_or(dates.date_created);
        dates.date_last_saved = time(self.date_last_saved.as_deref())?;
        // Jellyfin leaves it empty on items whose local metadata it read
        // (their values are stored); without one a scan here would read
        // it again.
        dates.date_last_refreshed =
            time(self.date_last_refreshed.as_deref())?.or(dates.date_last_saved);
        dates.date_last_media_added = time(self.date_last_media_added.as_deref())?;
        Ok(())
    }

    fn set_values(&self, item: &mut Item) {
        let values = &mut item.values;
        values.genres = list(self.genres.as_deref());
        values.studios = list(self.studios.as_deref());
        values.tags = list(self.tags.as_deref());
        values.artists = list(self.artists.as_deref());
        values.album_artists = list(self.album_artists.as_deref());
    }

    /// The fields kept per kind: episodes, series, collections, tracks,
    /// videos' aspect ratio and files.
    fn set_kind_data(&self, item: &mut Item, data: Option<&Value>, target: &PathMap) {
        let number = |name: &str| {
            data.and_then(|data| data.get(name))
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
        };
        let text = |name: &str| {
            data.and_then(|data| data.get(name))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        // Tracks and albums, measured by `AudioNormalizationTask`.
        item.lufs = source_values::narrow_float(self.lufs);
        match item.kind {
            ItemKind::Episode => {
                item.episode = Some(EpisodeData {
                    index_number_end: number("IndexNumberEnd"),
                    airs_before_season: number("AirsBeforeSeasonNumber"),
                    airs_after_season: number("AirsAfterSeasonNumber"),
                    airs_before_episode: number("AirsBeforeEpisodeNumber"),
                });
            }
            ItemKind::Series => {
                item.series = Some(SeriesData {
                    status: text("Status").and_then(|name| name.parse::<SeriesStatus>().ok()),
                    air_days: air_days(data),
                    air_time: text("AirTime"),
                    display_order: text("DisplayOrder"),
                });
            }
            ItemKind::BoxSet => {
                item.box_set = Some(BoxSetData {
                    display_order: text("DisplayOrder"),
                });
            }
            ItemKind::Audio => {
                item.audio = Some(AudioData {
                    album: self.album.clone(),
                    normalization_gain: source_values::narrow_float(self.normalization_gain),
                    // Read from the imported streams.
                    has_lyrics: false,
                });
            }
            _ => {}
        }
        if item.kind.is_video() {
            item.aspect_ratio = text("AspectRatio").filter(|ratio| !ratio.is_empty());
        }
        if has_file(item) {
            let has_subtitles = data
                .and_then(|data| data.get("HasSubtitles"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            item.file = Some(FileData {
                size: self.size,
                file_modified: Some(item.dates.date_modified),
                container: text("Container"),
                width: source_values::narrow(self.width).filter(|width| *width > 0),
                height: source_values::narrow(self.height).filter(|height| *height > 0),
                total_bitrate: source_values::narrow(self.total_bitrate),
                has_subtitles,
                timestamp: text("Timestamp")
                    .and_then(|value| value.parse::<TransportStreamTimestamp>().ok()),
                sidecar_files: sidecar_files(data, target),
                ..FileData::default()
            });
        }
    }
}

/// Whether a scan gives an item of this kind file facts: a file (not a
/// folder or a virtual item) of a playable kind.
fn has_file(item: &Item) -> bool {
    let playable = matches!(
        item.kind,
        ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::Video
            | ItemKind::MusicVideo
            | ItemKind::Trailer
            | ItemKind::Audio
            | ItemKind::AudioBook
            | ItemKind::Book
            | ItemKind::Photo
    );
    playable && !item.is_folder && !item.is_virtual && item.path.is_some()
}

/// The sidecar files Jellyfin matched (`SubtitleFiles`, then
/// `AudioFiles`), mapped to this host, as a scan records them so an
/// unchanged file is not probed again.
fn sidecar_files(data: Option<&Value>, target: &PathMap) -> Vec<String> {
    let mut files = Vec::new();
    for list in ["SubtitleFiles", "AudioFiles"] {
        let Some(paths) = data
            .and_then(|data| data.get(list))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for path in paths {
            if let Some(path) = path.as_str() {
                files.push(target.map(path).to_string_lossy().into_owned());
            }
        }
    }
    files
}

/// A `|`-joined list column, empty parts left out.
fn list(text: Option<&str>) -> Vec<String> {
    text.unwrap_or_default()
        .split(LIST_SEPARATOR)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `{"RemoteTrailers": [...]}` when the item has any (the one `data`
/// field read here).
fn remote_trailers(data: Option<&Value>) -> Option<Value> {
    let trailers = data?.get("RemoteTrailers")?;
    let any = trailers.as_array().is_some_and(|list| !list.is_empty());
    any.then(|| serde_json::json!({ "RemoteTrailers": trailers }))
}

/// `AirDays`, as names (stored as names or as `DayOfWeek` numbers).
fn air_days(data: Option<&Value>) -> Vec<String> {
    let Some(days) = data
        .and_then(|data| data.get("AirDays"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for day in days {
        if let Some(name) = day.as_str() {
            names.push(name.to_owned());
        } else if let Some(name) = day
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .and_then(|index| DAYS_OF_WEEK.get(index))
        {
            names.push((*name).to_owned());
        }
    }
    names
}

/// The item's link columns as ids.
pub(crate) struct SourceLinks {
    pub parent: Option<Uuid>,
    pub top_parent: Option<Uuid>,
    pub owner: Option<Uuid>,
    pub series: Option<Uuid>,
    pub season: Option<Uuid>,
}
