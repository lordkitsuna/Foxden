//! The `BaseItemDto` parts `DtoService` takes from the item alone
//! (`AttachBasicFields`, `AttachPeople`, `AttachStudios`): the requested
//! fields and what each item kind always shows.

use std::collections::BTreeMap;
use std::path::Path;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::DayOfWeek;
use foxden_model::generated::enums::ExtraType;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::enums::MetadataField;
use foxden_model::generated::enums::VideoType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemPerson;
use foxden_model::generated::objects::MediaUrl;
use foxden_model::generated::objects::NameGuidPair;
use foxden_model::generated::objects::PathSubstitution;
use uuid::Uuid;

use crate::DtoOptions;

/// Server settings the fields depend on.
#[derive(Debug, Clone, Copy)]
pub struct FieldSettings<'a> {
    /// Program data, under which by-name items (genres, studios) live.
    pub data_dir: &'a Path,
    /// Case of by-name ids (`EnableNormalizedItemByNameIds` off: sensitive).
    pub by_name_case: PathCase,
    /// The server's `PathSubstitutions`.
    pub path_substitutions: &'a [PathSubstitution],
}

/// Fills the requested fields and the kind's own properties of `dto`.
pub fn add_item_fields(
    dto: &mut BaseItemDto,
    item: &Item,
    options: &DtoOptions,
    settings: &FieldSettings<'_>,
) {
    add_text_fields(dto, item, options, settings);
    add_list_fields(dto, item, options, settings);
    add_kind_fields(dto, item, options);
    add_size_fields(dto, item, options);
}

/// Names, settings, dates and paths.
fn add_text_fields(
    dto: &mut BaseItemDto,
    item: &Item,
    options: &DtoOptions,
    settings: &FieldSettings<'_>,
) {
    let wants = |field| options.contains_field(field);
    if wants(ItemFields::DateCreated) {
        dto.date_created = Some(JfDateTime::from(item.dates.date_created));
    }
    if wants(ItemFields::Settings) {
        dto.locked_fields = Some(locked_fields(item));
        dto.lock_data = Some(item.is_locked);
        dto.forced_sort_name
            .clone_from(&item.names.forced_sort_name);
        dto.preferred_metadata_country_code
            .clone_from(&item.metadata.preferred_country_code);
        dto.preferred_metadata_language
            .clone_from(&item.metadata.preferred_language);
    }
    if wants(ItemFields::DisplayPreferencesId) {
        dto.display_preferences_id = Some(display_preferences_id(item));
    }
    if wants(ItemFields::Overview) {
        dto.overview.clone_from(&item.overview);
    }
    if wants(ItemFields::OriginalTitle) {
        dto.original_title.clone_from(&item.names.original_title);
    }
    if wants(ItemFields::ParentId) {
        dto.parent_id = display_parent_id(item).map(JfGuid::from);
    }
    if wants(ItemFields::Path) {
        dto.path = item.path.as_deref().map(|path| mapped_path(path, settings));
    }
    if wants(ItemFields::EnableMediaSourceDisplay) {
        dto.enable_media_source_display = Some(true);
    }
    if wants(ItemFields::SortName) {
        dto.sort_name = Some(item.names.sort_name.clone());
    }
    if wants(ItemFields::CustomRating) {
        dto.custom_rating.clone_from(&item.ratings.custom_rating);
    }
    if wants(ItemFields::RemoteTrailers) {
        let mut trailers = Vec::new();
        for trailer in item.remote_trailers() {
            trailers.push(MediaUrl {
                name: trailer.name,
                url: Some(trailer.url),
            });
        }
        dto.remote_trailers = Some(trailers);
    }
    if wants(ItemFields::Taglines) {
        dto.taglines = Some(
            item.tagline
                .iter()
                .filter(|line| !line.is_empty())
                .cloned()
                .collect(),
        );
    }
}

/// Tags, genres, studios, people, provider ids and production locations.
fn add_list_fields(
    dto: &mut BaseItemDto,
    item: &Item,
    options: &DtoOptions,
    settings: &FieldSettings<'_>,
) {
    let wants = |field| options.contains_field(field);
    let data_dir = settings.data_dir;
    let case = settings.by_name_case;
    if wants(ItemFields::People) {
        dto.people = Some(people(item));
    }
    if wants(ItemFields::Studios) {
        let mut studios = Vec::new();
        for name in item.values.studios.iter().filter(|name| !name.is_empty()) {
            let id = foxden_core::studio_id(name, data_dir, case);
            studios.push(name_guid_pair(name, id));
        }
        dto.studios = Some(studios);
    }
    if wants(ItemFields::Tags) {
        dto.tags = Some(item.values.tags.clone());
    }
    if wants(ItemFields::Genres) {
        dto.genres = Some(item.values.genres.clone());
        let music = has_music_genres(item.kind);
        let mut genres = Vec::new();
        for name in item.values.genres.iter().filter(|name| !name.is_empty()) {
            let id = if music {
                foxden_core::music_genre_id(name, data_dir, case)
            } else {
                foxden_core::genre_id(name, data_dir, case)
            };
            genres.push(name_guid_pair(name, id));
        }
        dto.genre_items = Some(genres);
    }
    if wants(ItemFields::ProviderIds) {
        let mut ids = BTreeMap::new();
        for entry in item.provider_ids.iter() {
            ids.insert(entry.provider.clone(), Some(entry.id.clone()));
        }
        dto.provider_ids = Some(ids);
    }
    if wants(ItemFields::ProductionLocations)
        && (!item.production_locations.is_empty() || item.kind == ItemKind::Movie)
    {
        dto.production_locations = Some(item.production_locations.clone());
    }
}

/// Episode, season, series, audio and video properties.
fn add_kind_fields(dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
    if let Some(episode) = item
        .episode
        .as_ref()
        .filter(|_| item.kind == ItemKind::Episode)
    {
        dto.index_number_end = episode.index_number_end;
        if options.contains_field(ItemFields::SpecialEpisodeNumbers) {
            dto.airs_after_season_number = episode.airs_after_season;
            dto.airs_before_episode_number = episode.airs_before_episode;
            dto.airs_before_season_number = episode.airs_before_season;
        }
    }
    if matches!(item.kind, ItemKind::Episode | ItemKind::Season) {
        dto.series_id = item.links.series_id.map(|id| JfGuid::from(id.as_uuid()));
    }
    if item.kind == ItemKind::Episode {
        dto.season_id = item.links.season_id.map(|id| JfGuid::from(id.as_uuid()));
    }
    if item.kind == ItemKind::Series {
        let series = item.series.clone().unwrap_or_default();
        dto.air_days = Some(
            series
                .air_days
                .iter()
                .filter_map(|day| day.parse::<DayOfWeek>().ok())
                .collect(),
        );
        dto.air_time = series.air_time;
        dto.status = series.status.map(|status| status.as_str().to_owned());
        dto.display_order = series.display_order;
    }
    if item.kind == ItemKind::BoxSet {
        dto.display_order = item
            .box_set
            .as_ref()
            .and_then(|box_set| box_set.display_order.clone());
    }
    if has_artists(item.kind) {
        dto.artists = Some(item.values.artists.clone());
    }
    if has_album_artists(item.kind) {
        dto.album_artist = item.values.album_artists.first().cloned();
    }
    if item.kind.is_video() {
        dto.aspect_ratio.clone_from(&item.aspect_ratio);
        dto.video_type = Some(VideoType::VideoFile);
        if item.file.as_ref().is_some_and(|file| file.has_subtitles) {
            dto.has_subtitles = Some(true);
        }
        dto.extra_type = item
            .extra_type
            .and_then(|extra| extra.as_str().parse::<ExtraType>().ok());
    }
}

/// Width, height and HD, from the file.
fn add_size_fields(dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
    let file = item.file.as_ref();
    let width = file.and_then(|file| file.width).unwrap_or(0);
    let height = file.and_then(|file| file.height).unwrap_or(0);
    if options.contains_field(ItemFields::Width) && width > 0 {
        dto.width = Some(width);
    }
    if options.contains_field(ItemFields::Height) && height > 0 {
        dto.height = Some(height);
    }
    // `IsHD` is only ever sent as true.
    if options.contains_field(ItemFields::IsHD) && height >= 720 {
        dto.is_hd = Some(true);
    }
}

/// The locked fields under their API names.
fn locked_fields(item: &Item) -> Vec<MetadataField> {
    item.metadata
        .locked_fields
        .iter()
        .filter_map(|field| field.as_str().parse::<MetadataField>().ok())
        .collect()
}

/// `BaseItem.DisplayPreferencesId`: the id for plain folders and
/// libraries, else the MD5 of the .NET type name.
fn display_preferences_id(item: &Item) -> String {
    let id = if matches!(item.kind, ItemKind::Folder | ItemKind::CollectionFolder) {
        item.id.as_uuid()
    } else {
        item.kind
            .dotnet_type_name()
            .map_or(item.id.as_uuid(), foxden_core::md5_guid)
    };
    id.simple().to_string()
}

/// `DisplayParentId`: an episode's season, a season's series, else the
/// parent. The empty id is left out (Jellyfin writes `null`).
fn display_parent_id(item: &Item) -> Option<Uuid> {
    let id = match item.kind {
        ItemKind::Episode => item.links.season_id,
        ItemKind::Season => item.links.series_id,
        _ => item.links.parent_id,
    };
    id.map(|id| id.as_uuid()).filter(|id| !id.is_nil())
}

/// The path as clients see it, after the first matching substitution.
fn mapped_path(path: &str, settings: &FieldSettings<'_>) -> String {
    if path.contains("://") && !path.starts_with("file://") {
        return path.to_owned();
    }
    for substitution in settings.path_substitutions {
        if let Some(mapped) =
            foxden_core::replace_sub_path(path, &substitution.from, &substitution.to)
        {
            return mapped;
        }
    }
    path.to_owned()
}

/// `AttachPeople`: by sort order (unset last), then actors, guest stars,
/// directors, writers, producers and composers ahead of the rest. Every
/// person has a `Person` item in Jellyfin (`GetPerson` creates it).
fn people(item: &Item) -> Vec<BaseItemPerson> {
    let mut people: Vec<&ItemPerson> = item.people.iter().collect();
    people.sort_by_key(|person| {
        (
            person.sort_order.unwrap_or(i32::MAX),
            kind_rank(person.kind),
        )
    });
    let mut list = Vec::with_capacity(people.len());
    for person in people {
        let Ok(kind) = person.kind.as_str().parse() else {
            continue;
        };
        list.push(BaseItemPerson {
            id: JfGuid::from(person.id.as_uuid()),
            name: Some(person.name.clone()),
            role: person.role.clone(),
            r#type: kind,
            ..BaseItemPerson::default()
        });
    }
    list
}

/// The people order's second key.
const fn kind_rank(kind: PersonKind) -> u8 {
    match kind {
        PersonKind::Actor => 0,
        PersonKind::GuestStar => 1,
        PersonKind::Director => 2,
        PersonKind::Writer => 3,
        PersonKind::Producer | PersonKind::Composer => 4,
        _ => 10,
    }
}

fn name_guid_pair(name: &str, id: ItemId) -> NameGuidPair {
    NameGuidPair {
        id: JfGuid::from(id.as_uuid()),
        name: Some(name.to_owned()),
    }
}

/// `IHasMusicGenres`.
const fn has_music_genres(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicArtist | ItemKind::MusicVideo
    )
}

/// `IHasArtist`.
pub(crate) const fn has_artists(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicVideo
    )
}

/// `IHasAlbumArtist`.
pub(crate) const fn has_album_artists(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Audio | ItemKind::MusicAlbum)
}

#[cfg(test)]
mod tests {
    use foxden_core::EpisodeData;
    use foxden_core::FileData;
    use foxden_core::SeriesData;
    use foxden_core::SeriesStatus;
    use serde_json::Value;
    use serde_json::json;

    use super::*;
    use crate::QueryParams;

    const DATA: &str = "/var/lib/jellyfin";

    fn item(kind: ItemKind, path: &str, name: &str) -> Item {
        let id = ItemId::from_key(kind, path, DATA, PathCase::Sensitive).expect("has a type");
        let mut item = Item::new(id, kind, name);
        item.path = Some(path.to_owned());
        item
    }

    fn fields_json(item: &Item, fields: &str, substitutions: &[PathSubstitution]) -> Value {
        let query = QueryParams::from_query(&format!("fields={fields}"));
        let options = DtoOptions::from_query(&query, None).expect("valid");
        let settings = FieldSettings {
            data_dir: Path::new(DATA),
            by_name_case: PathCase::Insensitive,
            path_substitutions: substitutions,
        };
        let mut dto = BaseItemDto::default();
        add_item_fields(&mut dto, item, &options, &settings);
        serde_json::to_value(dto).expect("json")
    }

    fn person(name: &str, kind: PersonKind, sort_order: Option<i32>) -> ItemPerson {
        ItemPerson {
            id: foxden_core::person_id(name, Path::new(DATA), PathCase::Insensitive),
            name: name.to_owned(),
            kind,
            role: None,
            sort_order,
            image_url: None,
        }
    }

    #[test]
    fn people_put_sort_order_then_actors_first() {
        let mut movie = item(ItemKind::Movie, "/m/Heat.mkv", "Heat");
        movie.people = vec![
            person("Michael Mann", PersonKind::Director, None),
            person("Elliot Goldenthal", PersonKind::Composer, None),
            person("Al Pacino", PersonKind::Actor, Some(1)),
            person("Robert De Niro", PersonKind::Actor, Some(0)),
            person("Art Linson", PersonKind::Producer, None),
            person("Val Kilmer", PersonKind::Actor, None),
        ];
        movie.people[2].role = Some("Vincent Hanna".to_owned());
        let json = fields_json(&movie, "People", &[]);
        let names: Vec<&str> = json["People"]
            .as_array()
            .expect("people")
            .iter()
            .map(|person| person["Name"].as_str().expect("name"))
            .collect();
        assert_eq!(
            names,
            [
                "Robert De Niro",
                "Al Pacino",
                "Val Kilmer",
                "Michael Mann",
                "Elliot Goldenthal",
                "Art Linson"
            ],
            "producers and composers tie, list order kept"
        );
        let pacino = &json["People"][1];
        assert_eq!(pacino["Role"], "Vincent Hanna");
        assert_eq!(pacino["Type"], "Actor");
        assert_eq!(
            pacino["Id"],
            movie.people[2].id.as_uuid().simple().to_string()
        );
        let none = fields_json(&item(ItemKind::Movie, "/m/A.mkv", "A"), "People", &[]);
        assert_eq!(none["People"], json!([]), "an empty list, not left out");
    }

    #[test]
    fn genres_and_studios_carry_by_name_ids() {
        let data = Path::new(DATA);
        let mut movie = item(ItemKind::Movie, "/m/Heat.mkv", "Heat");
        movie.values.genres = vec!["Crime".to_owned(), String::new()];
        movie.values.studios = vec!["Warner Bros.".to_owned()];
        movie.values.tags = vec!["heist".to_owned()];
        let json = fields_json(&movie, "Genres,Studios,Tags", &[]);
        assert_eq!(json["Genres"], json!(["Crime", ""]), "names as stored");
        let crime = foxden_core::genre_id("Crime", data, PathCase::Insensitive);
        assert_eq!(
            json["GenreItems"],
            json!([{"Name": "Crime", "Id": crime.as_uuid().simple().to_string()}]),
            "empty names have no item"
        );
        let warner = foxden_core::studio_id("Warner Bros.", data, PathCase::Insensitive);
        assert_eq!(
            json["Studios"][0]["Id"],
            warner.as_uuid().simple().to_string()
        );
        assert_eq!(json["Tags"], json!(["heist"]));
        let mut song = item(ItemKind::Audio, "/music/a.flac", "A");
        song.values.genres = vec!["Crime".to_owned()];
        let json = fields_json(&song, "Genres", &[]);
        let music = foxden_core::music_genre_id("Crime", data, PathCase::Insensitive);
        assert_eq!(
            json["GenreItems"][0]["Id"],
            music.as_uuid().simple().to_string(),
            "songs have music genres"
        );
        let plain = fields_json(&movie, "", &[]);
        for absent in ["Genres", "GenreItems", "Studios", "Tags", "People"] {
            assert!(plain.get(absent).is_none(), "{absent} not asked for");
        }
    }

    #[test]
    fn remote_trailers_when_asked_for() {
        let mut movie = item(ItemKind::Movie, "/media/movies/A.mkv", "A");
        assert_eq!(
            fields_json(&movie, "RemoteTrailers", &[])["RemoteTrailers"],
            json!([]),
            "an empty list when there are none"
        );
        movie.set_remote_trailer_urls(&["https://www.youtube.com/watch?v=abc123".to_owned()]);
        assert_eq!(
            fields_json(&movie, "RemoteTrailers", &[])["RemoteTrailers"],
            json!([{ "Url": "https://www.youtube.com/watch?v=abc123" }])
        );
        assert!(
            fields_json(&movie, "Taglines", &[])
                .get("RemoteTrailers")
                .is_none(),
            "only when asked for"
        );
    }

    #[test]
    fn aspect_ratios_and_collection_display_orders() {
        let mut movie = item(ItemKind::Movie, "/media/movies/Heat.mkv", "Heat");
        assert!(fields_json(&movie, "", &[]).get("AspectRatio").is_none());
        movie.aspect_ratio = Some("2.39:1".to_owned());
        assert_eq!(fields_json(&movie, "", &[])["AspectRatio"], "2.39:1");
        let collection = item(ItemKind::BoxSet, "/data/collections/Heists", "Heists");
        assert_eq!(
            fields_json(&collection, "", &[])["DisplayOrder"],
            "PremiereDate",
            "Jellyfin's default"
        );
    }

    #[test]
    fn settings_text_and_paths() {
        let mut movie = item(ItemKind::Movie, "/media/movies/Heat.mkv", "Heat");
        movie.is_locked = true;
        movie.names.forced_sort_name = Some("Heat 1995".to_owned());
        movie.metadata.locked_fields = vec![foxden_core::MetadataField::Cast];
        movie.metadata.preferred_language = Some("en".to_owned());
        movie.tagline = Some("A Los Angeles crime saga".to_owned());
        movie.provider_ids.set("Imdb", "tt0113277");
        let substitutions = [PathSubstitution {
            from: "/media".to_owned(),
            to: "//nas/media".to_owned(),
        }];
        let json = fields_json(
            &movie,
            "Settings,Taglines,ProviderIds,Path,SortName,ProductionLocations,DisplayPreferencesId",
            &substitutions,
        );
        assert_eq!(json["LockData"], true);
        assert_eq!(json["LockedFields"], json!(["Cast"]));
        assert_eq!(json["ForcedSortName"], "Heat 1995");
        assert_eq!(json["PreferredMetadataLanguage"], "en");
        assert_eq!(json["Taglines"], json!(["A Los Angeles crime saga"]));
        assert_eq!(json["ProviderIds"], json!({"Imdb": "tt0113277"}));
        assert_eq!(json["Path"], "//nas/media/movies/Heat.mkv");
        assert_eq!(json["SortName"], "Heat");
        assert_eq!(json["ProductionLocations"], json!([]), "movies always");
        let movie_type = foxden_core::md5_guid("MediaBrowser.Controller.Entities.Movies.Movie");
        assert_eq!(
            json["DisplayPreferencesId"],
            movie_type.simple().to_string()
        );
        let mut series = item(ItemKind::Series, "/tv/Show", "Show");
        series.tagline = Some(String::new());
        let json = fields_json(&series, "Taglines,ProductionLocations", &[]);
        assert_eq!(json["Taglines"], json!([]), "an empty tagline is none");
        assert!(json.get("ProductionLocations").is_none(), "only movies");
    }

    #[test]
    fn episodes_seasons_and_series() {
        let series = item(ItemKind::Series, "/tv/Show", "Show");
        let season = item(ItemKind::Season, "/tv/Show/Season 1", "Season 1");
        let mut episode = item(ItemKind::Episode, "/tv/Show/Season 1/E1.mkv", "Pilot");
        episode.links.series_id = Some(series.id);
        episode.links.season_id = Some(season.id);
        // Episodes loose in the series folder still show their season.
        episode.links.parent_id = Some(series.id);
        episode.episode = Some(EpisodeData {
            index_number_end: Some(2),
            airs_before_season: Some(1),
            ..EpisodeData::default()
        });
        let json = fields_json(&episode, "ParentId,SpecialEpisodeNumbers", &[]);
        let season_id = season.id.as_uuid().simple().to_string();
        assert_eq!(json["ParentId"], season_id, "the season");
        assert_eq!(json["SeasonId"], season_id);
        assert_eq!(json["SeriesId"], series.id.as_uuid().simple().to_string());
        assert_eq!(json["IndexNumberEnd"], 2);
        assert_eq!(json["AirsBeforeSeasonNumber"], 1);
        assert_eq!(json["VideoType"], "VideoFile");
        let mut with_series = series.clone();
        with_series.series = Some(SeriesData {
            status: Some(SeriesStatus::Ended),
            air_days: vec!["Monday".to_owned(), "Funday".to_owned()],
            air_time: Some("21:00".to_owned()),
            display_order: None,
        });
        let json = fields_json(&with_series, "", &[]);
        assert_eq!(json["Status"], "Ended");
        assert_eq!(json["AirDays"], json!(["Monday"]), "unknown days dropped");
        assert_eq!(json["AirTime"], "21:00");
        let json = fields_json(&series, "", &[]);
        assert_eq!(json["AirDays"], json!([]), "a series always has air days");
        assert!(json.get("VideoType").is_none(), "not a video");
    }

    #[test]
    fn sizes_and_audio() {
        let mut movie = item(ItemKind::Movie, "/m/Heat.mkv", "Heat");
        movie.file = Some(FileData {
            width: Some(1920),
            height: Some(720),
            ..FileData::default()
        });
        let json = fields_json(&movie, "Width,Height,IsHD", &[]);
        assert_eq!(
            (
                json["Width"].clone(),
                json["Height"].clone(),
                json["IsHD"].clone()
            ),
            (json!(1920), json!(720), json!(true))
        );
        movie.file = Some(FileData {
            height: Some(480),
            ..FileData::default()
        });
        let json = fields_json(&movie, "Width,Height,IsHD", &[]);
        assert!(json.get("HasSubtitles").is_none(), "only when true");
        movie.file = Some(FileData {
            height: Some(480),
            has_subtitles: true,
            ..FileData::default()
        });
        let json = fields_json(&movie, "Width,Height,IsHD", &[]);
        assert_eq!(json["HasSubtitles"], true);
        for absent in ["Width", "IsHD"] {
            assert!(
                json.get(absent).is_none(),
                "{absent}: zero or false is left out"
            );
        }
        let mut song = item(ItemKind::Audio, "/music/a.flac", "A");
        song.values.artists = vec!["Kraftwerk".to_owned()];
        song.values.album_artists = vec!["Kraftwerk".to_owned(), "Other".to_owned()];
        let json = fields_json(&song, "", &[]);
        assert_eq!(json["Artists"], json!(["Kraftwerk"]));
        assert_eq!(json["AlbumArtist"], "Kraftwerk");
    }
}
