//! `UserLibraryController` through the API router: one item, the root
//! folder, intros, local trailers, special features, favourites and
//! likes, with their `/Users/{userId}/...` forms.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use jf_core::ExtraType;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::PathCase;
use jf_model::generated::objects::BaseItemDto;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use common::Fixture;

/// A 200 JSON body, checked against `T`.
async fn ok<T: serde::de::DeserializeOwned>(
    f: &Fixture,
    method: Method,
    token: &str,
    uri: &str,
) -> Value {
    let (status, body) = common::send(f, method, token, uri, None).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<T>(&body).expect("the wire model");
    serde_json::from_str(&body).expect("JSON")
}

/// Heat's extras: two trailers, a featurette and a theme song.
async fn add_extras(f: &Fixture) -> [Item; 4] {
    let make = |path: &str, name: &str, extra_type| {
        let id =
            ItemId::from_key(ItemKind::Video, path, "/data", PathCase::Sensitive).expect("video");
        let mut extra = Item::new(id, ItemKind::Video, name);
        extra.path = Some(path.to_owned());
        extra.names.sort_name = name.to_lowercase();
        extra.extra_type = Some(extra_type);
        extra.links.owner_id = Some(f.heat.id);
        extra
    };
    let extras = [
        make("/movies/trailers/b.mkv", "Teaser", ExtraType::Trailer),
        make("/movies/trailers/a.mkv", "Main Trailer", ExtraType::Trailer),
        make("/movies/extras/c.mkv", "Making Of", ExtraType::Featurette),
        make("/movies/theme.mp3", "Theme", ExtraType::ThemeSong),
    ];
    for extra in &extras {
        f.database.items().save(extra).await.expect("extra");
    }
    extras
}

fn names(dtos: &Value) -> Vec<&str> {
    dtos.as_array()
        .expect("a list")
        .iter()
        .map(|dto| dto["Name"].as_str().expect("name"))
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn an_item_has_every_field(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!("/Items/{}", f.heat.id);
    let heat = ok::<BaseItemDto>(&f, Method::GET, "admin-token", &uri).await;
    assert_eq!(heat["Name"], "Heat");
    assert_eq!(heat["Overview"], "A heist goes wrong.");
    assert_eq!(heat["Genres"], json!(["Crime"]));
    assert_eq!(heat["People"], json!([]));
    assert_eq!(heat["Path"], "/movies/Heat.mkv");
    assert_eq!(heat["SpecialFeatureCount"], 0);
    assert!(heat["UserData"].is_object(), "user data");
    assert!(heat["CanDelete"].is_boolean(), "every field");
    let [admin, erin] = f.users;
    let legacy = format!("/Users/{admin}/Items/{}", f.heat.id);
    assert_eq!(
        ok::<BaseItemDto>(&f, Method::GET, "admin-token", &legacy).await,
        heat
    );
    let (status, _) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
    let for_erin = format!("/Users/{erin}/Items/{}", f.heat.id);
    let (status, _) = common::get(&f, "admin-token", &for_erin).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the route's user decides");
    let (status, _) = common::get(&f, "erin-token", &format!("{uri}?userId={admin}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another user");
    let (status, _) = common::get(&f, "key-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an API key names no user");
    let as_erin = format!("/Items/{}?userId={erin}", f.bluey.id);
    let bluey = ok::<BaseItemDto>(&f, Method::GET, "key-token", &as_erin).await;
    assert_eq!(bluey["Name"], "Bluey");
    let (status, _) = common::get(&f, "admin-token", &format!("/Items/{}", Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown item");
    let (status, _) = common::get(&f, "admin-token", "/Items/not-a-guid").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a GUID");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn the_root_folder_and_the_empty_id(pool: PgPool) {
    let f = common::fixture(pool).await;
    let root = ok::<BaseItemDto>(&f, Method::GET, "erin-token", "/Items/Root").await;
    assert_eq!(root["Type"], "UserRootFolder");
    assert_eq!(root["Name"], "Media Folders");
    let erin = f.users[1];
    let legacy = format!("/Users/{erin}/Items/Root");
    assert_eq!(
        ok::<BaseItemDto>(&f, Method::GET, "erin-token", &legacy).await,
        root
    );
    let empty = format!("/Items/{}", Uuid::nil());
    assert_eq!(
        ok::<BaseItemDto>(&f, Method::GET, "erin-token", &empty).await,
        root,
        "the empty id is the root folder"
    );
    let intros = format!("/Items/{}/Intros", f.bluey.id);
    let result = ok::<Value>(&f, Method::GET, "erin-token", &intros).await;
    assert_eq!(
        result,
        json!({"Items": [], "TotalRecordCount": 0, "StartIndex": 0})
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn trailers_and_special_features(pool: PgPool) {
    let f = common::fixture(pool).await;
    add_extras(&f).await;
    let trailers = format!("/Items/{}/LocalTrailers", f.heat.id);
    let list = ok::<Vec<BaseItemDto>>(&f, Method::GET, "admin-token", &trailers).await;
    assert_eq!(names(&list), ["Main Trailer", "Teaser"], "by sort name");
    assert_eq!(list[0]["ExtraType"], "Trailer");
    let features = format!("/Items/{}/SpecialFeatures", f.heat.id);
    let list = ok::<Vec<BaseItemDto>>(&f, Method::GET, "admin-token", &features).await;
    assert_eq!(names(&list), ["Making Of"], "no trailers or theme songs");
    let admin = f.users[0];
    let legacy = format!("/Users/{admin}/Items/{}/SpecialFeatures", f.heat.id);
    assert_eq!(
        names(&ok::<Vec<BaseItemDto>>(&f, Method::GET, "admin-token", &legacy).await),
        ["Making Of"]
    );
    let none = format!("/Items/{}/LocalTrailers", f.bluey.id);
    assert_eq!(
        ok::<Vec<BaseItemDto>>(&f, Method::GET, "admin-token", &none).await,
        json!([])
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn favourites_and_likes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let favorite = format!("/UserFavoriteItems/{}", f.bluey.id);
    let data = ok::<Value>(&f, Method::POST, "erin-token", &favorite).await;
    assert_eq!(data["IsFavorite"], true);
    assert_eq!(data["Key"], f.bluey.user_data_key.as_str());
    let data = ok::<Value>(&f, Method::DELETE, "erin-token", &favorite).await;
    assert_eq!(data["IsFavorite"], false);
    let rating = format!("/UserItems/{}/Rating", f.bluey.id);
    let data = ok::<Value>(
        &f,
        Method::POST,
        "erin-token",
        &format!("{rating}?likes=true"),
    )
    .await;
    assert_eq!(
        (data["Likes"].clone(), data["Rating"].clone()),
        (json!(true), json!(10.0))
    );
    let data = ok::<Value>(
        &f,
        Method::POST,
        "erin-token",
        &format!("{rating}?likes=false"),
    )
    .await;
    assert_eq!(
        (data["Likes"].clone(), data["Rating"].clone()),
        (json!(false), json!(1.0))
    );
    let data = ok::<Value>(&f, Method::POST, "erin-token", &rating).await;
    assert!(data.get("Rating").is_none(), "no likes clears the rating");
    ok::<Value>(
        &f,
        Method::POST,
        "erin-token",
        &format!("{rating}?likes=true"),
    )
    .await;
    let data = ok::<Value>(&f, Method::DELETE, "erin-token", &rating).await;
    assert!(data.get("Likes").is_none(), "deleted");
    let erin = f.users[1];
    let legacy = format!("/Users/{erin}/FavoriteItems/{}", f.bluey.id);
    let data = ok::<Value>(&f, Method::POST, "erin-token", &legacy).await;
    assert_eq!(data["IsFavorite"], true, "the obsolete form");
    let favorites =
        common::list(&f, "erin-token", "/Items?recursive=true&filters=IsFavorite").await;
    assert_eq!(common::names(&favorites), ["Bluey"]);
    let (status, _) = common::send(
        &f,
        Method::POST,
        "erin-token",
        &format!("/UserFavoriteItems/{}", f.heat.id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
}
