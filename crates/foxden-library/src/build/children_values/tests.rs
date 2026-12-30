use chrono::TimeZone;
use foxden_core::AudioData;
use foxden_core::PathCase;

use super::*;

fn item(kind: ItemKind, path: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("a type");
    let mut item = Item::new(id, kind, path);
    item.is_folder = matches!(
        kind,
        ItemKind::MusicAlbum | ItemKind::MusicArtist | ItemKind::Season | ItemKind::Series
    );
    item
}

fn date(year: i32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, 5, 1, 0, 0, 0)
        .single()
        .expect("a date")
}

fn track(path: &str, artist: &str, genre: &str, year: Option<i32>) -> Item {
    let mut track = item(ItemKind::Audio, path);
    track.run_time_ticks = Some(100);
    track.values.artists = vec![artist.to_owned()];
    track.values.album_artists = vec!["Lumen Drift".to_owned()];
    track.values.genres = vec![genre.to_owned()];
    track.dates.premiere_date = year.map(date);
    track.audio = Some(AudioData {
        album: Some("Night Cartography".to_owned()),
        ..AudioData::default()
    });
    track
}

#[test]
fn albums_take_their_tracks_values() {
    let mut album = item(ItemKind::MusicAlbum, "/m/Night Cart");
    let songs = [
        track("/m/1.flac", "Orla", "Electronic", Some(2021)),
        track("/m/2.flac", "Lumen Drift", "electronic", Some(2019)),
        track("/m/3.flac", "Lumen Drift", "Ambient", None),
    ];
    let children: Vec<&Item> = songs.iter().collect();
    apply(&mut album, &children);
    assert_eq!(album.run_time_ticks, Some(300));
    assert_eq!(album.dates.premiere_date, Some(date(2019)), "the earliest");
    assert_eq!(album.dates.production_year, Some(2019));
    assert_eq!(
        album.values.genres,
        ["Electronic", "Ambient"],
        "case folded"
    );
    assert_eq!(
        album.values.artists,
        ["Lumen Drift", "Orla"],
        "most frequent first"
    );
    assert_eq!(album.names.name, "Night Cartography", "from the album tag");

    let mut locked = item(ItemKind::MusicAlbum, "/m/Locked");
    locked.is_locked = true;
    apply(&mut locked, &children);
    assert_eq!(locked.run_time_ticks, Some(300), "run time still");
    assert!(locked.values.genres.is_empty(), "nothing else");
}

#[test]
fn albums_take_the_musicbrainz_ids_most_tracks_give() {
    let with = |path: &str, group: Option<&str>| {
        let mut song = track(path, "Orla", "Ambient", None);
        song.provider_ids.set("MusicBrainzAlbum", "release-a");
        if let Some(group) = group {
            song.provider_ids.set("MusicBrainzReleaseGroup", group);
        }
        song
    };
    let songs = [
        with("/m/1.flac", Some("group-b")),
        with("/m/2.flac", Some("group-c")),
        with("/m/3.flac", Some("group-c")),
    ];
    let children: Vec<&Item> = songs.iter().collect();
    let mut album = item(ItemKind::MusicAlbum, "/m/Night Cart");
    album.provider_ids.set("MusicBrainzAlbum", "RELEASE-A");
    album
        .provider_ids
        .set("MusicBrainzReleaseGroup", "group-old");
    apply(&mut album, &children);
    assert_eq!(
        album.provider_ids.get("MusicBrainzAlbum"),
        Some("RELEASE-A"),
        "the same id in another case is kept"
    );
    assert_eq!(
        album.provider_ids.get("MusicBrainzReleaseGroup"),
        Some("group-c"),
        "the most frequent replaces the album's"
    );
    assert_eq!(album.provider_ids.get("MusicBrainzAlbumArtist"), None);

    // Most tracks without one: the album keeps what it has.
    let songs = [
        with("/m/1.flac", Some("group-b")),
        with("/m/2.flac", None),
        with("/m/3.flac", None),
    ];
    let children: Vec<&Item> = songs.iter().collect();
    let mut album = item(ItemKind::MusicAlbum, "/m/Night Cart");
    apply(&mut album, &children);
    assert_eq!(album.provider_ids.get("MusicBrainzReleaseGroup"), None);
}

#[test]
fn years_need_every_child_without_dates() {
    let mut season = item(ItemKind::Season, "/tv/S1");
    let mut first = item(ItemKind::Episode, "/tv/S1/E1");
    first.dates.production_year = Some(2020);
    let second = item(ItemKind::Episode, "/tv/S1/E2");
    apply(&mut season, &[&first, &second]);
    assert_eq!(season.dates.production_year, None, "one has no year");
    let mut second = second;
    second.dates.production_year = Some(2018);
    apply(&mut season, &[&first, &second]);
    assert_eq!(season.dates.production_year, Some(2018));
}

#[test]
fn collections_rate_by_their_least_restrictive_item() {
    let mut collection = item(ItemKind::BoxSet, "/c/Heists");
    let mut heat = item(ItemKind::Movie, "/m/Heat.mkv");
    heat.ratings.official_rating = Some("R".to_owned());
    heat.dates.premiere_date = Some(date(1995));
    let mut up = item(ItemKind::Movie, "/m/Up.mkv");
    up.ratings.official_rating = Some("PG".to_owned());
    up.dates.premiere_date = Some(date(2009));
    apply_to_linked(&mut collection, &[&heat, &up], "us");
    assert_eq!(collection.ratings.official_rating.as_deref(), Some("PG"));
    assert_eq!(collection.dates.production_year, Some(1995));
    assert_eq!(
        collection.run_time_ticks, None,
        "collections keep no run time"
    );
}

#[test]
fn series_note_their_newest_file() {
    let mut series = item(ItemKind::Series, "/tv/Show");
    let mut old = item(ItemKind::Episode, "/tv/Show/E1");
    old.dates.date_created = date(2020);
    let mut new = item(ItemKind::Episode, "/tv/Show/E2");
    new.dates.date_created = date(2024);
    let mut missing = item(ItemKind::Episode, "/tv/Show/E3");
    missing.is_virtual = true;
    missing.dates.date_created = date(2025);
    apply(&mut series, &[&old, &new, &missing]);
    assert_eq!(series.dates.date_last_media_added, Some(date(2024)));
}
