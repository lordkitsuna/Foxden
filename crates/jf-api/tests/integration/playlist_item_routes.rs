//! `/Playlists/{playlistId}/Items` and moves, through the API router.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use jf_core::Item;
use jf_core::ItemId;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

async fn create(f: &Fixture, token: &str, ids: &[&Item]) -> String {
    let ids: Vec<String> = ids.iter().map(|item| id(item)).collect();
    let (status, text) =
        common::post(f, token, "/Playlists", &json!({"Name": "Mix", "Ids": ids})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let result: Value = serde_json::from_str(&text).expect("JSON");
    result["Id"].as_str().expect("an id").to_owned()
}

/// The names and playlist item ids listed, and the total.
async fn listed(f: &Fixture, token: &str, uri: &str) -> (Vec<String>, Vec<String>, i64) {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    let result: Value = serde_json::from_str(&body).expect("JSON");
    let items = result["Items"].as_array().expect("items");
    let names = items
        .iter()
        .map(|item| item["Name"].as_str().expect("a name").to_owned())
        .collect();
    let entries = items
        .iter()
        .map(|item| {
            item["PlaylistItemId"]
                .as_str()
                .expect("an entry id")
                .to_owned()
        })
        .collect();
    (
        names,
        entries,
        result["TotalRecordCount"].as_i64().expect("a total"),
    )
}

async fn names(f: &Fixture, playlist: &str) -> Vec<String> {
    listed(f, "admin-token", &format!("/Playlists/{playlist}/Items"))
        .await
        .0
}

async fn no_content(f: &Fixture, method: Method, token: &str, uri: &str) {
    let (status, body) = common::send(f, method, token, uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{uri}: {body}");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn list_add_remove_move(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mix = create(&f, "admin-token", &[&f.heat, &f.alien]).await;
    let (names_now, entries, total) =
        listed(&f, "admin-token", &format!("/Playlists/{mix}/Items")).await;
    assert_eq!(
        (names_now, total),
        (vec!["Heat".to_owned(), "Alien".to_owned()], 2)
    );
    assert_eq!(
        entries,
        [id(&f.heat), id(&f.alien)],
        "entry ids are item ids"
    );
    let page = listed(
        &f,
        "admin-token",
        &format!("/Playlists/{mix}/Items?startIndex=1&limit=5"),
    )
    .await;
    assert_eq!((page.0, page.2), (vec!["Alien".to_owned()], 2));
    let add = format!(
        "/Playlists/{mix}/Items?ids={},{}",
        id(&f.bluey),
        id(&f.heat)
    );
    no_content(&f, Method::POST, "admin-token", &add).await;
    assert_eq!(
        names(&f, &mix).await,
        ["Heat", "Alien", "Bluey"],
        "repeats ignored"
    );
    let to_front = format!("/Playlists/{mix}/Items/{}/Move/0", id(&f.bluey));
    no_content(&f, Method::POST, "admin-token", &to_front).await;
    assert_eq!(names(&f, &mix).await, ["Bluey", "Heat", "Alien"]);
    let remove = format!(
        "/Playlists/{mix}/Items?entryIds={}",
        id(&f.heat).to_uppercase()
    );
    no_content(&f, Method::DELETE, "admin-token", &remove).await;
    assert_eq!(names(&f, &mix).await, ["Bluey", "Alien"], "any GUID form");
    let bad = format!("/Playlists/{mix}/Items/{}/Move/x", id(&f.bluey));
    assert_eq!(
        common::send(&f, Method::POST, "admin-token", &bad, None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn shared_users_see_what_they_may(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mix = create(&f, "admin-token", &[&f.heat, &f.bluey, &f.alien]).await;
    let erin = f.users[1].simple();
    let list = format!("/Playlists/{mix}/Items");
    assert_eq!(
        common::get(&f, "erin-token", &list).await.0,
        StatusCode::NOT_FOUND,
        "not shared"
    );
    let share = format!("/Playlists/{mix}/Users/{erin}");
    common::post(&f, "admin-token", &share, &json!({"CanEdit": false})).await;
    let (names_seen, _, total) = listed(&f, "erin-token", &list).await;
    assert_eq!(
        (names_seen, total),
        (vec!["Bluey".to_owned()], 1),
        "only Kids"
    );
    let for_admin = format!("{list}?userId={}", f.users[0].simple());
    assert_eq!(
        common::get(&f, "erin-token", &for_admin).await.0,
        StatusCode::FORBIDDEN
    );
    let add = format!("{list}?ids={}", id(&f.bluey));
    assert_eq!(
        common::send(&f, Method::POST, "erin-token", &add, None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let remove = format!("{list}?entryIds={}", id(&f.bluey));
    assert_eq!(
        common::send(&f, Method::DELETE, "erin-token", &remove, None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    common::post(&f, "admin-token", &share, &json!({"CanEdit": true})).await;
    let to_front = format!("/Playlists/{mix}/Items/{}/Move/0", id(&f.bluey));
    no_content(&f, Method::POST, "erin-token", &to_front).await;
    assert_eq!(
        names(&f, &mix).await,
        ["Heat", "Bluey", "Alien"],
        "already first of what erin sees: unchanged"
    );
    no_content(&f, Method::DELETE, "key-token", &remove).await;
    assert_eq!(
        names(&f, &mix).await,
        ["Heat", "Alien"],
        "an API key removes"
    );
    let missing = "/Playlists/00000000000000000000000000000001/Items?entryIds=x";
    assert_eq!(
        common::send(&f, Method::DELETE, "key-token", missing, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let stored = f
        .database
        .items()
        .get(ItemId::from_uuid(mix.parse().expect("GUID")))
        .await;
    assert!(stored.expect("reads").is_some());
}
