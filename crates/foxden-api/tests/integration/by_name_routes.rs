//! `/Genres`, `/MusicGenres`, `/Studios`, `/Persons` and their items
//! through the API router.

use crate::common;

use std::path::Path;

use axum::http::StatusCode;
use chrono::Utc;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_library::build::SortSettings;
use foxden_library::scan;
use foxden_library::scan::ByNameSettings;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

/// Genres, studios and people on the movies, a song with a genre in a
/// music library, and the by-name items for them.
async fn with_names(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.values.studios = vec!["Warner Bros.".to_owned()];
    heat.people = vec![
        person("Al Pacino", PersonKind::Actor),
        person("Michael Mann", PersonKind::Director),
    ];
    let mut alien = f.alien.clone();
    alien.values.genres = vec!["Horror".to_owned(), "Crime".to_owned()];
    alien.people = vec![person("Sigourney Weaver", PersonKind::Actor)];
    let mut bluey = f.bluey.clone();
    bluey.values.genres = vec!["Family".to_owned()];
    for movie in [heat, alien, bluey] {
        f.database.items().save(&movie).await.expect("saves");
    }
    let music = common::add_library(f, "Music", LibraryType::Music).await;
    let mut can = common::item(ItemKind::MusicArtist, "/music/Can", "Can", Some(&music));
    can.dates.production_year = Some(1968);
    common::save_under(f, &can, &music).await;
    let mut song = common::item(ItemKind::Audio, "/music/Can/a.flac", "Song", Some(&can));
    song.is_folder = false;
    song.media_type = Some(MediaType::Audio);
    song.values.genres = vec!["Rock".to_owned(), "Rock/Pop".to_owned()];
    song.values.artists = vec!["Can".to_owned(), "Damo Suzuki".to_owned()];
    song.values.album_artists = vec!["Can".to_owned()];
    common::save_under(f, &song, &can).await;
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
}

fn person(name: &str, kind: PersonKind) -> ItemPerson {
    ItemPerson {
        id: foxden_core::person_id(name, Path::new("/data"), PathCase::Insensitive),
        name: name.to_owned(),
        kind,
        role: None,
        sort_order: None,
        image_url: None,
    }
}

async fn music_library(f: &Fixture) -> String {
    let all = common::list(f, "admin-token", "/Items").await;
    all["Items"]
        .as_array()
        .expect("libraries")
        .iter()
        .find(|library| library["Name"] == "Music")
        .and_then(|library| library["Id"].as_str())
        .expect("the music library")
        .to_owned()
}

#[foxden_test_database::test]
async fn genres_and_studios_of_visible_items(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let genres = common::list(&f, "admin-token", "/Genres").await;
    assert_eq!(
        common::names(&genres),
        ["Crime", "Family", "Horror"],
        "no music genres"
    );
    assert_eq!(genres["TotalRecordCount"], 3);
    assert_eq!(genres["Items"][0]["Type"], "Genre");
    assert!(
        genres["Items"][0].get("UserData").is_none(),
        "user data off"
    );
    assert_eq!(
        common::names(&common::list(&f, "erin-token", "/Genres").await),
        ["Family"]
    );
    let in_movies = format!("/Genres?parentId={}", f.movies.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &in_movies).await),
        ["Crime", "Horror"]
    );
    let of_heat = format!("/Genres?parentId={}", f.heat.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &of_heat).await),
        ["Crime"],
        "one item"
    );
    let music = format!("/Genres?parentId={}", music_library(&f).await);
    let rock = common::list(&f, "admin-token", &music).await;
    assert_eq!(common::names(&rock), ["Rock", "Rock/Pop"]);
    assert_eq!(rock["Items"][0]["Type"], "MusicGenre", "music library");
    assert_eq!(
        common::names(&common::list(&f, "admin-token", "/MusicGenres").await),
        ["Rock", "Rock/Pop"]
    );
    let paged = common::list(
        &f,
        "admin-token",
        "/Genres?startIndex=1&limit=1&sortOrder=Descending",
    )
    .await;
    assert_eq!(common::names(&paged), ["Family"]);
    assert_eq!(paged["TotalRecordCount"], 3, "the real total");
    let starts = common::list(&f, "admin-token", "/Genres?nameStartsWith=h").await;
    assert_eq!(common::names(&starts), ["Horror"]);
    let counted = common::list(&f, "admin-token", "/Genres?includeItemTypes=Movie").await;
    let crime = &counted["Items"][0];
    assert_eq!(
        (crime["MovieCount"].clone(), crime["SeriesCount"].clone()),
        (Value::from(2), Value::from(0))
    );
    assert_eq!(crime["ChildCount"], 2);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", "/Studios").await),
        ["Warner Bros."]
    );
    assert!(common::names(&common::list(&f, "erin-token", "/Studios").await).is_empty());
}

#[foxden_test_database::test]
async fn favourite_genres(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let horror = foxden_core::genre_id("Horror", Path::new("/data"), PathCase::Insensitive);
    let (status, body) = common::post(
        &f,
        "admin-token",
        &format!("/UserFavoriteItems/{horror}"),
        &Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let favorites = common::list(&f, "admin-token", "/Genres?isFavorite=true").await;
    assert_eq!(common::names(&favorites), ["Horror"]);
}

#[foxden_test_database::test]
async fn people_by_credit(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let everyone = common::list(&f, "admin-token", "/Persons").await;
    assert_eq!(
        common::names(&everyone),
        ["Al Pacino", "Michael Mann", "Sigourney Weaver"]
    );
    assert_eq!(everyone["Items"][0]["Type"], "Person");
    let directors = common::list(&f, "admin-token", "/Persons?personTypes=Director").await;
    assert_eq!(common::names(&directors), ["Michael Mann"]);
    let actors = common::list(&f, "admin-token", "/Persons?excludePersonTypes=Director").await;
    assert_eq!(common::names(&actors), ["Al Pacino", "Sigourney Weaver"]);
    let in_alien = format!("/Persons?appearsInItemId={}", f.alien.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &in_alien).await),
        ["Sigourney Weaver"]
    );
    let search = common::list(&f, "admin-token", "/Persons?searchTerm=PACINO&limit=5").await;
    assert_eq!(common::names(&search), ["Al Pacino"]);
    let one = common::list(&f, "admin-token", "/Persons?limit=1").await;
    assert_eq!(common::names(&one), ["Al Pacino"]);
}

/// `appearsInItemId` lists the credits of an item the caller may see,
/// else no one (Jellyfin lists them to anyone); an API key sees every
/// item.
#[foxden_test_database::test]
async fn people_of_hidden_items_are_not_listed(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let in_alien = format!("/Persons?appearsInItemId={}", f.alien.id);
    let erin = common::list(&f, "erin-token", &in_alien).await;
    assert!(common::names(&erin).is_empty(), "Erin sees only Kids");
    assert_eq!(erin["TotalRecordCount"], 0);
    let key = common::list(&f, "key-token", &in_alien).await;
    assert_eq!(common::names(&key), ["Sigourney Weaver"]);
}

#[foxden_test_database::test]
async fn one_by_name_item(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let get_json = |uri: String| {
        let f = &f;
        async move {
            let (status, body) = common::get(f, "admin-token", &uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            serde_json::from_str::<Value>(&body).expect("JSON")
        }
    };
    let crime = get_json("/Genres/Crime".to_owned()).await;
    let id = foxden_core::genre_id("Crime", Path::new("/data"), PathCase::Insensitive);
    assert_eq!(crime["Id"], id.as_uuid().simple().to_string());
    assert_eq!(crime["Type"], "Genre");
    let lower = get_json("/Genres/crime".to_owned()).await;
    assert_eq!(lower["Id"], crime["Id"], "names ignore case");
    let new = get_json("/Genres/Sci-Fi".to_owned()).await;
    assert_eq!(new["Name"], "Sci-Fi", "a slug falls back to the name");
    let pacino = get_json("/Persons/Al%20Pacino".to_owned()).await;
    assert_eq!(pacino["Type"], "Person");
    assert_eq!(pacino["Name"], "Al Pacino");
    let studio = get_json("/Studios/Warner%20Bros.".to_owned()).await;
    assert_eq!(studio["Type"], "Studio");
    let rock = get_json("/MusicGenres/Rock".to_owned()).await;
    assert_eq!(rock["Type"], "MusicGenre");
    let slug = get_json("/MusicGenres/Rock-Pop".to_owned()).await;
    assert_eq!(slug["Name"], "Rock/Pop", "a slug's - read as /");
}

#[foxden_test_database::test]
async fn artists_and_album_artists(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let artists = common::list(&f, "admin-token", "/Artists").await;
    assert_eq!(common::names(&artists), ["Can", "Damo Suzuki"]);
    assert_eq!(artists["Items"][0]["Type"], "MusicArtist");
    assert!(artists["Items"][0]["UserData"].is_object(), "user data on");
    let album_artists = common::list(&f, "admin-token", "/Artists/AlbumArtists").await;
    assert_eq!(common::names(&album_artists), ["Can"]);
    let by_year = common::list(&f, "admin-token", "/Artists?years=1968").await;
    assert_eq!(
        common::names(&by_year),
        ["Can"],
        "filters apply to the artists"
    );
    assert!(common::names(&common::list(&f, "erin-token", "/Artists").await).is_empty());
    let videos = common::list(&f, "admin-token", "/Artists?mediaTypes=Video").await;
    assert!(
        common::names(&videos).is_empty(),
        "no artist credited on a video"
    );
    // A by-name Can as well (e.g. locked): the folder still wins.
    let by_name_can = foxden_core::artist_id("Can", Path::new("/data"), PathCase::Insensitive);
    let mut stray = foxden_core::Item::new(by_name_can, ItemKind::MusicArtist, "Can");
    stray.is_folder = true;
    f.database.items().save(&stray).await.expect("saves");
    let (_, body) = common::get(&f, "admin-token", "/Artists/Can").await;
    let can: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(can["Id"], artists["Items"][0]["Id"], "the library folder");
    assert_eq!(can["IsFolder"], true);
    let (_, body) = common::get(&f, "erin-token", "/Artists/Can").await;
    let hidden: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        hidden["Id"],
        by_name_can.as_uuid().simple().to_string(),
        "not the folder of a library she cannot see (stricter than Jellyfin)"
    );
    let (_, body) = common::get(&f, "admin-token", "/Artists/Damo%20Suzuki").await;
    let damo: Value = serde_json::from_str(&body).expect("JSON");
    let id = foxden_core::artist_id("Damo Suzuki", Path::new("/data"), PathCase::Insensitive);
    assert_eq!(damo["Id"], id.as_uuid().simple().to_string(), "by name");
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/UserFavoriteItems/{id}"),
        &Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let favorites = common::list(&f, "admin-token", "/Artists?filters=IsFavorite").await;
    assert_eq!(common::names(&favorites), ["Damo Suzuki"]);
}
