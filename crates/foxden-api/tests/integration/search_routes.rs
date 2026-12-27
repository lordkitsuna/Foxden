//! `/Search/Hints` through the API router.

use crate::common;

use std::path::Path;

use axum::http::StatusCode;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_library::build::SortSettings;
use foxden_library::scan;
use foxden_library::scan::ByNameSettings;
use foxden_model::generated::objects::SearchHintResult;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

/// Al Pacino in Heat, a genre, and a song by Alice Coltrane on an album.
async fn with_names(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.people = vec![ItemPerson {
        id: foxden_core::person_id("Al Pacino", Path::new("/data"), PathCase::Insensitive),
        name: "Al Pacino".to_owned(),
        kind: PersonKind::Actor,
        role: None,
        sort_order: None,
        image_url: None,
    }];
    f.database.items().save(&heat).await.expect("saves");
    let music = common::add_library(f, "Music", LibraryType::Music).await;
    let album = common::item(
        ItemKind::MusicAlbum,
        "/music/Journey",
        "Journey in Satchidananda",
        Some(&music),
    );
    common::save_under(f, &album, &music).await;
    let mut song = common::item(
        ItemKind::Audio,
        "/music/Journey/1.flac",
        "Alabama",
        Some(&album),
    );
    song.is_folder = false;
    song.media_type = Some(MediaType::Audio);
    song.values.artists = vec!["Alice Coltrane".to_owned()];
    common::save_under(f, &song, &album).await;
    let mut loose = common::item(
        ItemKind::Audio,
        "/music/Alright.flac",
        "Alright",
        Some(&music),
    );
    loose.is_folder = false;
    loose.media_type = Some(MediaType::Audio);
    common::save_under(f, &loose, &music).await;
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

async fn hints(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<SearchHintResult>(&body).expect("a SearchHintResult");
    serde_json::from_str(&body).expect("JSON")
}

fn names(result: &Value) -> Vec<&str> {
    result["SearchHints"]
        .as_array()
        .expect("hints")
        .iter()
        .map(|hint| hint["Name"].as_str().expect("name"))
        .collect()
}

#[foxden_test_database::test]
async fn items_and_people_match(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let al = hints(&f, "admin-token", "/Search/Hints?searchTerm=al").await;
    let mut found = names(&al);
    found.sort_unstable();
    assert_eq!(
        found,
        ["Al Pacino", "Alabama", "Alice Coltrane", "Alien", "Alright"],
        "items, a person and a by-name artist"
    );
    assert_eq!(al["TotalRecordCount"], 5);
    let song = al["SearchHints"]
        .as_array()
        .expect("hints")
        .iter()
        .find(|hint| hint["Name"] == "Alabama")
        .expect("the song");
    assert_eq!(song["Album"], "Journey in Satchidananda");
    assert_eq!(song["Artists"], serde_json::json!(["Alice Coltrane"]));
    assert_eq!(song["ItemId"], song["Id"]);
    let loose = al["SearchHints"]
        .as_array()
        .expect("hints")
        .iter()
        .find(|hint| hint["Name"] == "Alright")
        .expect("the loose song");
    assert!(
        loose.get("Album").is_none(),
        "its folder is a library, not an album"
    );
    let asked = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=al&includeItemTypes=Person&excludeItemTypes=Person&mediaTypes=Video",
    )
    .await;
    assert_eq!(
        names(&asked),
        ["Al Pacino"],
        "asking for kinds drops exclusions and media types"
    );
    let no_people = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=al&includePeople=false",
    )
    .await;
    assert!(!names(&no_people).contains(&"Al Pacino"));
    let only_people = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=al&includeItemTypes=Person",
    )
    .await;
    assert_eq!(names(&only_people), ["Al Pacino"]);
    let by_name = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=al&includeMedia=false",
    )
    .await;
    let mut by_name = names(&by_name);
    by_name.sort_unstable();
    assert_eq!(by_name, ["Al Pacino", "Alice Coltrane"], "no media items");
    let paged = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=al&startIndex=1&limit=2",
    )
    .await;
    assert_eq!(names(&paged).len(), 2);
    assert_eq!(paged["TotalRecordCount"], 5, "all matches");
}

#[foxden_test_database::test]
async fn restrictions_and_artists(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_names(&f).await;
    let erin = hints(&f, "erin-token", "/Search/Hints?searchTerm=heat").await;
    assert!(names(&erin).is_empty(), "not her library");
    let movies = format!("/Search/Hints?searchTerm=a&parentId={}", f.movies.id);
    let in_movies = hints(&f, "admin-token", &movies).await;
    let mut in_movies = names(&in_movies);
    in_movies.sort_unstable();
    assert_eq!(in_movies, ["Alien", "Heat"], "under the parent, no people");
    let artists = hints(
        &f,
        "admin-token",
        "/Search/Hints?searchTerm=coltrane&includeItemTypes=MusicArtist",
    )
    .await;
    assert_eq!(names(&artists), ["Alice Coltrane"]);
    assert_eq!(artists["SearchHints"][0]["Type"], "MusicArtist");
    let (status, _) = common::get(&f, "admin-token", "/Search/Hints").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a term is required");
}

/// `item` saved with an image of each of `kinds`, each written at its
/// own second.
async fn with_images(f: &Fixture, item: &Item, kinds: &[ImageType]) -> Item {
    let mut item = item.clone();
    for (second, kind) in (1..).zip(kinds) {
        let time = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, second).single();
        let path = format!("/images/{}.jpg", kind.as_str());
        item.images.push(ItemImage::new(*kind, path, time));
    }
    f.database.items().save(&item).await.expect("saves");
    item
}

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

#[foxden_test_database::test]
async fn hints_carry_own_and_inherited_images(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movies = with_images(&f, &f.movies, &[ImageType::Thumb, ImageType::Backdrop]).await;
    let heat = with_images(&f, &f.heat, &[ImageType::Primary]).await;
    let alien = with_images(&f, &f.alien, &[ImageType::Backdrop]).await;

    let result = hints(&f, "admin-token", "/Search/Hints?searchTerm=heat").await;
    let hint = &result["SearchHints"][0];
    assert_eq!(hint["Name"], "Heat");
    let poster = image_tag(&heat, &heat.images[0]);
    assert_eq!(hint["PrimaryImageTag"], poster, "its own poster");
    let ratio = hint["PrimaryImageAspectRatio"].as_f64().expect("a ratio");
    assert!((ratio - 2.0 / 3.0).abs() < 1e-9, "a movie's shape: {ratio}");
    assert_eq!(hint["ThumbImageItemId"], id(&movies), "the library's thumb");
    assert_eq!(hint["ThumbImageTag"], image_tag(&movies, &movies.images[0]));
    assert_eq!(hint["BackdropImageItemId"], id(&movies));
    assert_eq!(
        hint["BackdropImageTag"],
        image_tag(&movies, &movies.images[1])
    );

    let result = hints(&f, "admin-token", "/Search/Hints?searchTerm=alien").await;
    let hint = &result["SearchHints"][0];
    assert_eq!(hint["Name"], "Alien");
    assert!(hint.get("PrimaryImageTag").is_none(), "no poster: {hint}");
    assert_eq!(hint["BackdropImageItemId"], id(&alien), "its own backdrop");
    assert_eq!(
        hint["BackdropImageTag"],
        image_tag(&alien, &alien.images[0])
    );
    assert_eq!(hint["ThumbImageItemId"], id(&movies));
}

/// The tag Jellyfin gives `image` of `owner`: the MD5 of the owner's
/// path and the image's write time in ticks.
fn image_tag(owner: &Item, image: &ItemImage) -> String {
    let ticks = image
        .date_modified
        .map_or(0, foxden_core::dotnet_date::ticks);
    let path = owner.path.as_deref().unwrap_or_default();
    foxden_core::md5_guid(&format!("{path}{ticks}"))
        .simple()
        .to_string()
}
