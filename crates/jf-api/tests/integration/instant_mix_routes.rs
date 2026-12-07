//! The `InstantMix` routes through the API router.

use crate::common;

use std::path::Path;

use axum::http::StatusCode;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_core::PathCase;
use jf_library::build::SortSettings;
use jf_library::scan;
use jf_library::scan::ByNameSettings;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

/// The music library: Can (Krautrock) with the album Tago Mago
/// (Krautrock) holding four songs.
struct Music {
    library: Item,
    artist: Item,
    album: Item,
    /// Krautrock; Krautrock and Rock; Jazz; no genre.
    songs: [Item; 4],
}

async fn with_music(f: &Fixture) -> Music {
    let library = common::add_library(f, "Music", LibraryType::Music).await;
    let mut artist = common::item(ItemKind::MusicArtist, "/music/Can", "Can", Some(&library));
    artist.values.genres = vec!["Krautrock".to_owned()];
    common::save_under(f, &artist, &library).await;
    let mut album = common::item(
        ItemKind::MusicAlbum,
        "/music/Can/Tago Mago",
        "Tago Mago",
        Some(&artist),
    );
    album.values.genres = vec!["krautrock".to_owned()];
    common::save_under(f, &album, &artist).await;
    let genres: [&[&str]; 4] = [&["Krautrock"], &["Krautrock", "Rock"], &["Jazz"], &[]];
    let mut songs = Vec::new();
    for (index, song_genres) in genres.into_iter().enumerate() {
        let path = format!("/music/Can/Tago Mago/{index}.flac");
        let mut song = common::item(
            ItemKind::Audio,
            &path,
            &format!("Song {index}"),
            Some(&album),
        );
        song.is_folder = false;
        song.media_type = Some(MediaType::Audio);
        song.values.genres = song_genres.iter().map(|&genre| genre.to_owned()).collect();
        common::save_under(f, &song, &album).await;
        songs.push(song);
    }
    let sort = SortSettings::default();
    let settings = ByNameSettings {
        data_dir: Path::new("/data"),
        path_case: PathCase::Insensitive,
        sort: &sort,
        now: Utc::now(),
    };
    scan::refresh_by_name_items(&f.database, &settings)
        .await
        .expect("refreshes");
    Music {
        library,
        artist,
        album,
        songs: songs.try_into().expect("four songs"),
    }
}

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// The names in the result, in order, and the total.
async fn mix(f: &Fixture, token: &str, uri: &str) -> (Vec<String>, i64) {
    let result: Value = common::list(f, token, uri).await;
    let names = result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|song| song["Name"].as_str().expect("a name").to_owned())
        .collect();
    assert_eq!(result["StartIndex"], 0, "{uri}");
    (names, result["TotalRecordCount"].as_i64().expect("a total"))
}

/// The names sorted (the mix is random).
async fn sorted_mix(f: &Fixture, uri: &str) -> Vec<String> {
    let (mut names, total) = mix(f, "admin-token", uri).await;
    assert_eq!(usize::try_from(total).ok(), Some(names.len()), "{uri}");
    names.sort();
    names
}

fn song_names(indexes: &[usize]) -> Vec<String> {
    indexes
        .iter()
        .map(|index| format!("Song {index}"))
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn songs_sharing_the_genres(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let [krautrock, rock, jazz, _] = &music.songs;
    let (names, total) = mix(
        &f,
        "admin-token",
        &format!("/Songs/{}/InstantMix", id(rock)),
    )
    .await;
    assert_eq!(names[0], "Song 1", "the song itself comes first");
    assert_eq!(total, 2);
    assert_eq!(names[1], "Song 0");
    let (names, _) = mix(
        &f,
        "admin-token",
        &format!("/Items/{}/InstantMix", id(krautrock)),
    )
    .await;
    assert_eq!(names[0], "Song 0", "any route follows the item's kind");
    let (names, _) = mix(
        &f,
        "admin-token",
        &format!("/Songs/{}/InstantMix", id(jazz)),
    )
    .await;
    assert_eq!(names, ["Song 2"]);
    let album = format!("/Albums/{}/InstantMix", id(&music.album));
    assert_eq!(
        sorted_mix(&f, &album).await,
        song_names(&[0, 1]),
        "case ignored"
    );
    let artist = format!("/Artists/{}/InstantMix", id(&music.artist));
    assert_eq!(sorted_mix(&f, &artist).await, song_names(&[0, 1]));
    let by_id = format!("/Artists/InstantMix?id={}", id(&music.artist));
    assert_eq!(sorted_mix(&f, &by_id).await, song_names(&[0, 1]));
    let library = format!("/Items/{}/InstantMix", id(&music.library));
    assert_eq!(
        sorted_mix(&f, &library).await,
        song_names(&[0, 1, 2]),
        "a folder's songs' genres"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn music_genres(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_music(&f).await;
    assert_eq!(
        sorted_mix(&f, "/MusicGenres/Rock/InstantMix").await,
        song_names(&[1])
    );
    assert_eq!(
        sorted_mix(&f, "/MusicGenres/Unknown/InstantMix").await,
        Vec::<String>::new()
    );
    let genre = jf_core::music_genre_id("Jazz", Path::new("/data"), PathCase::Insensitive);
    let uri = format!("/MusicGenres/InstantMix?id={}", genre.as_uuid().simple());
    assert_eq!(sorted_mix(&f, &uri).await, song_names(&[2]));
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn limits_and_odd_items(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let [_, rock, _, none] = &music.songs;
    let uri = format!("/Songs/{}/InstantMix?limit=1", id(rock));
    let (names, total) = mix(&f, "admin-token", &uri).await;
    assert_eq!(
        (names.len(), total),
        (1, 2),
        "the total counts the whole mix"
    );
    let uri = format!("/Songs/{}/InstantMix", id(none));
    let (names, total) = mix(&f, "admin-token", &uri).await;
    assert_eq!(
        (names[0].as_str(), total),
        ("Song 3", 4),
        "no genre: any songs"
    );
    let mut folder = common::item(
        ItemKind::Folder,
        "/music/Misc",
        "Misc",
        Some(&music.library),
    );
    folder.values.genres = vec!["Jazz".to_owned()];
    common::save_under(&f, &folder, &music.library).await;
    let uri = format!("/Items/{}/InstantMix", id(&folder));
    assert_eq!(
        sorted_mix(&f, &uri).await,
        song_names(&[2]),
        "the folder's own genres"
    );
    let uri = format!("/Items/{}/InstantMix", id(&f.heat));
    assert_eq!(
        mix(&f, "admin-token", &uri).await,
        (Vec::new(), 0),
        "a movie"
    );
    let (status, _) =
        common::get(&f, "erin-token", &format!("/Songs/{}/InstantMix", id(rock))).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "outside the user's libraries"
    );
    let (names, _) = mix(&f, "key-token", &format!("/Songs/{}/InstantMix", id(rock))).await;
    assert_eq!(names.len(), 2, "an API key sees everything");
    let (status, _) = common::get(&f, "admin-token", "/Artists/InstantMix?id=nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = common::get(&f, "admin-token", "/Artists/InstantMix").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let missing = "/Items/00000000000000000000000000000001/InstantMix";
    assert_eq!(
        common::get(&f, "admin-token", missing).await.0,
        StatusCode::NOT_FOUND
    );
}
