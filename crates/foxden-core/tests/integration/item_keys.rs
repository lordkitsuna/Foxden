//! Sort names, user data keys and presentation keys (Jellyfin's
//! `BaseItem`, `Video`, `Series`, `Season`, `Episode`, `Audio`,
//! `MusicAlbum`, `MusicArtist`).

use foxden_core::ExtraType;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ProviderIds;
use foxden_core::SeriesGrouping;
use foxden_core::SongKey;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_core::VideoExtra;
use uuid::Uuid;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn sort(kind: ItemKind, name: &str, numbers: (Option<i32>, Option<i32>)) -> String {
    let remove_words = strings(&["the", "a", "an"]);
    let remove_characters = strings(&[",", "&", "-", "{", "}", "'"]);
    let replace_characters = strings(&[".", "+", "%"]);
    let options = SortOptions {
        remove_words: &remove_words,
        remove_characters: &remove_characters,
        replace_characters: &replace_characters,
    };
    let input = SortInput {
        kind,
        name,
        forced: None,
        parent_index_number: numbers.0,
        index_number: numbers.1,
    };
    foxden_core::sort_name(&input, &options)
}

#[test]
fn sort_names_follow_the_server_settings() {
    let none = (None, None);
    assert_eq!(
        sort(ItemKind::Movie, " The Matrix ", none),
        "matrix",
        "leading word"
    );
    assert_eq!(
        sort(ItemKind::Movie, "Dawn of the Dead", none),
        "dawn of dead",
        "inner word"
    );
    assert_eq!(
        sort(ItemKind::Movie, "Pick a", none),
        "pick",
        "trailing word"
    );
    assert_eq!(
        sort(ItemKind::Movie, "Ocean's 11", none),
        "oceans 0000000011",
        "digits"
    );
    assert_eq!(
        sort(ItemKind::Movie, "Mr. & Mrs. Smith", none),
        "mr   mrs  smith",
        "characters"
    );
    assert_eq!(
        sort(ItemKind::Series, "Amélie", none),
        "amelie",
        "diacritics"
    );
    assert_eq!(
        sort(ItemKind::Person, "  The Rock", none),
        "The Rock",
        "people keep their names"
    );
}

#[test]
fn sort_name_overrides() {
    assert_eq!(
        sort(ItemKind::Season, "Season 1", (None, Some(1))),
        "0001",
        "season"
    );
    assert_eq!(
        sort(ItemKind::Season, "Specials", (None, None)),
        "Specials",
        "unnumbered season"
    );
    assert_eq!(
        sort(ItemKind::Episode, "Pilot", (Some(1), Some(2))),
        "001 - 0002 - Pilot",
        "episode"
    );
    assert_eq!(
        sort(ItemKind::Episode, "Pilot", (None, None)),
        "Pilot",
        "unnumbered episode"
    );
    assert_eq!(
        sort(ItemKind::Audio, "Song", (None, Some(3))),
        "0003 - Song",
        "track"
    );
    assert_eq!(
        sort(ItemKind::Audio, "Song", (Some(1), Some(3))),
        "0001 - 0003 - Song",
        "disc"
    );
    let forced = SortInput {
        kind: ItemKind::Movie,
        name: "x",
        forced: Some("Matrix 1"),
        parent_index_number: None,
        index_number: None,
    };
    let options = SortOptions {
        remove_words: &[],
        remove_characters: &[],
        replace_characters: &[],
    };
    assert_eq!(
        foxden_core::sort_name(&forced, &options),
        "matrix 0000000001",
        "forced"
    );
}

fn id(value: u128) -> ItemId {
    ItemId::from_uuid(Uuid::from_u128(value))
}

fn ids(pairs: &[(&str, &str)]) -> ProviderIds {
    let mut ids = ProviderIds::default();
    for (provider, value) in pairs {
        ids.set(provider, value);
    }
    ids
}

const ID: &str = "00000000-0000-0000-0000-000000000001";

#[test]
fn video_keys() {
    let movie = ids(&[("Tmdb", "949"), ("Imdb", "tt1")]);
    assert_eq!(
        foxden_core::video_user_data_keys(id(1), &movie, None),
        ["949", "tt1", ID],
        "movie"
    );
    let trailer = VideoExtra {
        extra_type: ExtraType::Trailer,
        run_time_ticks: Some(100),
    };
    assert_eq!(
        foxden_core::video_user_data_keys(id(1), &movie, Some(trailer)),
        ["tt1-trailer-100", "949-trailer-100", ID],
        "extra"
    );
    assert_eq!(
        foxden_core::video_user_data_keys(id(1), &ProviderIds::default(), None),
        [ID],
        "no ids"
    );
}

#[test]
fn tv_keys() {
    let series = foxden_core::series_user_data_keys(id(2), &ids(&[("Tvdb", "1"), ("Imdb", "tt2")]));
    let series_id = "00000000-0000-0000-0000-000000000002";
    assert_eq!(series, ["1", "tt2", series_id], "series");
    assert_eq!(
        foxden_core::season_user_data_keys(id(1), Some(&series), Some(1)),
        [
            "1001".to_owned(),
            "tt2001".to_owned(),
            format!("{series_id}001"),
            ID.to_owned()
        ],
        "season"
    );
    assert_eq!(
        foxden_core::episode_user_data_keys(id(1), Some(&series), Some(1), Some(2)),
        ["1001002", "tt2001002", ID],
        "episode, without the series id"
    );
    let only_id = strings(&[series_id]);
    assert_eq!(
        foxden_core::episode_user_data_keys(id(1), Some(&only_id), Some(1), Some(2)),
        [format!("{series_id}001002"), ID.to_owned()],
        "a series with only its id keeps it"
    );
    assert_eq!(
        foxden_core::episode_user_data_keys(id(1), Some(&series), None, Some(2)),
        [ID],
        "unnumbered"
    );
}

#[test]
fn music_keys() {
    let song = SongKey {
        album_artist: Some("A"),
        album: Some("B"),
        parent_index_number: Some(1),
        index_number: Some(2),
        name: "C",
    };
    assert_eq!(
        foxden_core::audio_user_data_keys(id(1), &song),
        ["A-B-0001-0002C", ID],
        "track"
    );
    let album_ids = ids(&[("MusicBrainzAlbum", "m"), ("MusicBrainzReleaseGroup", "g")]);
    assert_eq!(
        foxden_core::album_user_data_keys(id(1), Some("A"), "B", &album_ids),
        [
            "MusicAlbum-MusicBrainzReleaseGroup-g",
            "MusicAlbum-Musicbrainz-m",
            "A-B",
            ID
        ],
        "album"
    );
    assert_eq!(
        foxden_core::artist_user_data_keys(id(1), "Björk", &ids(&[("MusicBrainzArtist", "x")])),
        ["Artist-Musicbrainz-x", "Artist-Bjork", ID],
        "artist"
    );
    assert_eq!(
        foxden_core::artist_presentation_key("Björk"),
        "Artist-Bjork",
        "artist key"
    );
}

#[test]
fn presentation_keys() {
    let library = id(9);
    let grouping = SeriesGrouping {
        enabled: true,
        preferred_language: Some("en"),
        library_ids: &[library],
    };
    let keys = strings(&["1", "tt2", "x"]);
    assert_eq!(
        foxden_core::series_presentation_key(id(2), &keys, &grouping),
        format!("1-en-{library}"),
        "grouped series"
    );
    let plain = SeriesGrouping {
        enabled: false,
        ..grouping
    };
    assert_eq!(
        foxden_core::series_presentation_key(id(2), &keys, &plain),
        id(2).to_string(),
        "grouping off"
    );
    assert_eq!(
        foxden_core::series_presentation_key(id(2), &keys[2..], &grouping),
        id(2).to_string(),
        "no provider key"
    );
    assert_eq!(
        foxden_core::season_presentation_key(id(3), Some("k"), Some(1)),
        "k-001",
        "season"
    );
    assert_eq!(
        foxden_core::season_presentation_key(id(3), Some("k"), None),
        id(3).to_string(),
        "unnumbered"
    );
}
