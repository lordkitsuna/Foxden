//! P23.4d: playlists get a collage of their items' pictures and locked
//! collections their first member's picture, remade when the items
//! change.

use crate::common;

use std::time::Duration;

use axum::http::Method;
use axum::http::StatusCode;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_db::ItemQuery;
use foxden_library::build::SortSettings;
use foxden_library::scan;
use foxden_library::scan::ByNameSettings;
use image::Rgb;
use image::RgbImage;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// Gives `item` a poster of one colour.
async fn with_poster(f: &Fixture, folder: &std::path::Path, item: &Item, color: [u8; 3]) {
    let path = folder.join(format!("{}.png", id(item)));
    RgbImage::from_pixel(20, 30, Rgb(color))
        .save(&path)
        .expect("written");
    let mut stored = f
        .database
        .items()
        .get(item.id)
        .await
        .expect("reads")
        .expect("stored");
    stored.images.push(ItemImage::new(
        ImageType::Primary,
        path.to_string_lossy().into_owned(),
        None,
    ));
    f.database
        .items()
        .save_images(&stored)
        .await
        .expect("saved");
}

/// The item's primary image once it has one of `source` other than
/// `previous`.
async fn generated(
    f: &Fixture,
    id: ItemId,
    source: ImageSource,
    previous: Option<&str>,
) -> ItemImage {
    for _ in 0..100 {
        let item = f
            .database
            .items()
            .get(id)
            .await
            .expect("reads")
            .expect("stored");
        let image = item
            .images
            .into_iter()
            .find(|image| image.kind == ImageType::Primary && image.source == source);
        if let Some(image) = image.filter(|image| Some(image.path.as_str()) != previous) {
            return image;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {source:?} image");
}

#[foxden_test_database::test]
async fn playlists_get_a_collage_remade_when_items_change(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("temp dir");
    with_poster(&f, folder.path(), &f.heat, [255, 0, 0]).await;
    with_poster(&f, folder.path(), &f.alien, [0, 0, 255]).await;
    let body = json!({"Name": "Night", "Ids": [id(&f.heat), id(&f.alien)]});
    let (status, text) = common::post(&f, "admin-token", "/Playlists", &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let created: Value = serde_json::from_str(&text).expect("JSON");
    let playlist = ItemId::from_uuid(created["Id"].as_str().expect("id").parse().expect("GUID"));
    let collage = generated(&f, playlist, ImageSource::Collage, None).await;
    assert_eq!((collage.width, collage.height), (600, 600));
    let picture = image::open(&collage.path).expect("decodes").into_rgb8();
    assert_eq!(picture.get_pixel(150, 150).0, [255, 0, 0], "Heat first");
    assert_eq!(picture.get_pixel(150, 450).0, [0, 0, 255], "then Alien");
    let uri = format!(
        "/Playlists/{}/Items?entryIds={}",
        id_of(playlist),
        id(&f.alien)
    );
    let (status, text) = common::send(&f, Method::DELETE, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let remade = generated(&f, playlist, ImageSource::Collage, Some(&collage.path)).await;
    let picture = image::open(&remade.path).expect("decodes").into_rgb8();
    assert_eq!(picture.get_pixel(150, 450).0, [255, 0, 0], "Heat alone");
    assert!(
        !std::path::Path::new(&collage.path).exists(),
        "the old collage is gone"
    );
}

#[foxden_test_database::test]
async fn locked_collections_show_their_first_members_picture(pool: PgPool) {
    let f = common::fixture(pool).await;
    sqlx::query("UPDATE users SET enable_collection_management = true WHERE id = $1")
        .bind(f.users[0])
        .execute(f.database.pool())
        .await
        .expect("grants");
    let folder = tempfile::tempdir().expect("temp dir");
    with_poster(&f, folder.path(), &f.alien, [0, 0, 255]).await;
    let uri = format!(
        "/Collections?name=Crime&ids={},{}&isLocked=true",
        id(&f.heat),
        id(&f.alien)
    );
    let (status, text) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let created: Value = serde_json::from_str(&text).expect("JSON");
    let collection = ItemId::from_uuid(created["Id"].as_str().expect("id").parse().expect("GUID"));
    let picture = generated(&f, collection, ImageSource::Child, None).await;
    assert!(
        picture.path.ends_with(&format!("{}.png", id(&f.alien))),
        "{}",
        picture.path
    );
}

fn id_of(item: ItemId) -> String {
    item.as_uuid().simple().to_string()
}

#[foxden_test_database::test]
async fn genres_get_a_collage_after_scans(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("temp dir");
    with_poster(&f, folder.path(), &f.heat, [255, 0, 0]).await;
    let sort = SortSettings::default();
    let data_dir = folder.path().join("data");
    let settings = ByNameSettings {
        data_dir: &data_dir,
        path_case: PathCase::Insensitive,
        sort: &sort,
        now: Utc::now(),
    };
    scan::refresh_by_name_items(&f.database, &settings)
        .await
        .expect("by-name items");
    let changed = scan::refresh_dynamic_images(&f.database, &data_dir)
        .await
        .expect("images");
    assert!(changed >= 1, "{changed}");
    let query = ItemQuery {
        include_kinds: vec![ItemKind::Genre],
        include_by_name: true,
        ..ItemQuery::default()
    };
    let genres = f
        .database
        .items()
        .query(&query)
        .await
        .expect("genres")
        .items;
    let crime = genres
        .iter()
        .find(|genre| genre.names.name == "Crime")
        .expect("Crime");
    let collage = crime
        .images
        .iter()
        .find(|image| image.source == ImageSource::Collage)
        .expect("a collage");
    assert!(
        collage
            .path
            .starts_with(&data_dir.to_string_lossy().into_owned())
    );
    let again = scan::refresh_dynamic_images(&f.database, &data_dir)
        .await
        .expect("images");
    assert_eq!(again, 0, "the same pictures make no new collage");
}
