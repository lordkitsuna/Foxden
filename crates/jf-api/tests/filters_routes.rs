//! `/Items/Filters` and `/Items/Filters2` through the API router.

mod common;

use std::path::Path;

use axum::http::StatusCode;
use chrono::Utc;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_core::PathCase;
use jf_library::build::SortSettings;
use jf_library::scan;
use jf_library::scan::ByNameSettings;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;
use common::add_library;
use common::fixture;
use common::get;
use common::item;
use common::save_under;

/// Heat: Crime, PG-13... Alien: Horror and "crime", a tag, rated R;
/// Bluey: Family, rated G.
async fn with_values(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.ratings.official_rating = Some("R".to_owned());
    heat.values.tags = vec!["heist".to_owned()];
    let mut alien = f.alien.clone();
    alien.values.genres = vec!["Horror".to_owned(), "crime".to_owned()];
    alien.values.tags = vec!["Space".to_owned(), "HEIST".to_owned()];
    alien.ratings.official_rating = Some("r".to_owned());
    let mut bluey = f.bluey.clone();
    bluey.values.genres = vec!["Family".to_owned()];
    bluey.ratings.official_rating = Some("G".to_owned());
    for movie in [heat, alien, bluey] {
        f.database.items().save(&movie).await.expect("saves");
    }
    let mut trailer = item(
        ItemKind::Trailer,
        "/movies/Trailer.mkv",
        "Trailer",
        Some(&f.movies),
    );
    trailer.is_folder = false;
    trailer.dates.production_year = Some(2001);
    save_under(f, &trailer, &f.movies).await;
    let music = add_library(f, "Music", LibraryType::Music).await;
    let mut song = item(ItemKind::Audio, "/music/a.flac", "Song", Some(&music));
    song.is_folder = false;
    song.media_type = Some(MediaType::Audio);
    song.values.genres = vec!["Rock".to_owned()];
    save_under(f, &song, &music).await;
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

async fn json(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn legacy_filters_list_the_values(pool: PgPool) {
    let f = fixture(pool).await;
    with_values(&f).await;
    let all = json(&f, "admin-token", "/Items/Filters").await;
    assert_eq!(all["Years"], json!([1979, 1995, 2001]));
    assert_eq!(
        all["Genres"],
        json!(["crime", "Family", "Horror", "Rock"]),
        "once per name ignoring case; the first in sort order (lower case first) is kept"
    );
    assert_eq!(all["Tags"], json!(["heist", "Space"]));
    assert_eq!(all["OfficialRatings"], json!(["G", "r"]));
    let erin = json(&f, "erin-token", "/Items/Filters").await;
    assert_eq!(erin["Genres"], json!(["Family"]), "her library");
    let movies = json(
        &f,
        "admin-token",
        &format!("/Items/Filters?parentId={}", f.movies.id),
    )
    .await;
    assert_eq!(movies["OfficialRatings"], json!(["r"]));
    let empty = json(
        &f,
        "admin-token",
        &format!("/Items/Filters?parentId={}", f.heat.id),
    )
    .await;
    assert_eq!(
        empty,
        json!({"Genres": [], "Tags": [], "OfficialRatings": [], "Years": []}),
        "not a folder"
    );
    let trailers = json(&f, "admin-token", "/Items/Filters?includeItemTypes=Trailer").await;
    assert_eq!(
        trailers["Years"],
        json!([]),
        "trailers are listed from everywhere: Jellyfin answers nothing"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn filters2_lists_genre_items(pool: PgPool) {
    let f = fixture(pool).await;
    with_values(&f).await;
    let all = json(&f, "admin-token", "/Items/Filters2").await;
    let names: Vec<&str> = all["Genres"]
        .as_array()
        .expect("genres")
        .iter()
        .map(|genre| genre["Name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, ["Crime", "Family", "Horror"]);
    let crime = jf_core::genre_id("Crime", Path::new("/data"), PathCase::Insensitive);
    assert_eq!(all["Genres"][0]["Id"], crime.as_uuid().simple().to_string());
    assert_eq!(all["Tags"], json!([]));
    let kids = json(
        &f,
        "admin-token",
        &format!("/Items/Filters2?parentId={}", f.kids.id),
    )
    .await;
    assert_eq!(kids["Genres"][0]["Name"], "Family");
    assert_eq!(kids["Genres"].as_array().expect("genres").len(), 1);
    let music = json(&f, "admin-token", "/Items/Filters2?includeItemTypes=Audio").await;
    assert_eq!(music["Genres"][0]["Name"], "Rock", "music genres for songs");
    assert_eq!(music["Genres"].as_array().expect("genres").len(), 1);
}
