//! `POST`/`DELETE /UserPlayedItems/{itemId}` through the API router.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use chrono::Duration;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemKind;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// The admin's data for `item`.
async fn stored(f: &Fixture, item: &Item) -> Value {
    let uri = format!("/UserItems/{}/UserData", id(item));
    common::user_data(f, "admin-token", &uri, None).await
}

/// A user data response to `method` on `uri`.
async fn toggle(f: &Fixture, method: Method, token: &str, uri: &str) -> Value {
    let (status, body) = common::send(f, method, token, uri, None).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

#[foxden_test_database::test]
async fn one_item(pool: PgPool) {
    let f = common::fixture(pool).await;
    let data_uri = format!("/UserItems/{}/UserData", id(&f.heat));
    let earlier = json!({"PlaybackPositionTicks": 50, "PlayCount": 3});
    common::user_data(&f, "admin-token", &data_uri, Some(&earlier)).await;
    let uri = format!("/UserPlayedItems/{}?datePlayed=20240102030405", id(&f.heat));
    let dto = toggle(&f, Method::POST, "admin-token", &uri).await;
    assert_eq!(dto["Played"], true);
    assert_eq!(dto["PlayCount"], 4, "a date counts a play");
    assert_eq!(dto["PlaybackPositionTicks"], 0, "position reset");
    assert_eq!(dto["LastPlayedDate"], "2024-01-02T03:04:05.0000000Z");
    assert_eq!(dto["ItemId"], id(&f.heat));
    let uri = format!("/UserPlayedItems/{}", id(&f.heat));
    let dto = toggle(&f, Method::POST, "admin-token", &uri).await;
    assert_eq!(dto["PlayCount"], 4, "no date, no extra play");
    assert_eq!(
        dto["LastPlayedDate"], "2024-01-02T03:04:05.0000000Z",
        "kept"
    );
    let dto = toggle(&f, Method::DELETE, "admin-token", &uri).await;
    assert_eq!(dto["Played"], false);
    assert_eq!(dto["PlayCount"], 0);
    assert!(dto.get("LastPlayedDate").is_none(), "{dto}");
    let legacy = format!(
        "/Users/{}/PlayedItems/{}",
        f.users[0].simple(),
        id(&f.alien)
    );
    let dto = toggle(&f, Method::POST, "admin-token", &legacy).await;
    assert_eq!(dto["PlayCount"], 1, "at least one play");
    assert!(dto["LastPlayedDate"].is_string(), "now");
}

#[foxden_test_database::test]
async fn every_item_below_a_folder(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let (series, episodes) = common::add_show(&f).await;
    let mut missing = common::item(
        ItemKind::Episode,
        "/kids/Bluey Show/E3.mkv",
        "E3",
        Some(&series),
    );
    missing.is_folder = false;
    missing.is_virtual = true;
    missing.dates.premiere_date = Some(Utc::now() - Duration::days(30));
    common::save_under(&f, &missing, &series).await;
    let uri = format!("/UserPlayedItems/{}", id(&series));
    let dto = toggle(&f, Method::POST, "admin-token", &uri).await;
    assert_eq!(dto["Played"], true, "{dto}");
    assert_eq!(dto["PlayCount"], 0, "the folder's own data is untouched");
    for episode in &episodes {
        assert_eq!(stored(&f, episode).await["Played"], true);
    }
    assert_eq!(
        stored(&f, &missing).await["Played"],
        false,
        "missing episodes only for users who display them"
    );
    let mut unaired = common::item(
        ItemKind::Episode,
        "/kids/Bluey Show/E4.mkv",
        "E4",
        Some(&series),
    );
    unaired.is_folder = false;
    unaired.is_virtual = true;
    unaired.dates.premiere_date = Some(Utc::now() + Duration::days(2));
    common::save_under(&f, &unaired, &series).await;
    sqlx::query("UPDATE users SET display_missing_episodes = true WHERE id = $1")
        .bind(f.users[0])
        .execute(&pool)
        .await
        .expect("updates");
    let uri = format!("/UserPlayedItems/{}", id(&f.kids));
    toggle(&f, Method::POST, "admin-token", &uri).await;
    assert_eq!(
        stored(&f, &missing).await["Played"],
        true,
        "displayed: marked"
    );
    assert_eq!(stored(&f, &unaired).await["Played"], false, "never unaired");
    assert_eq!(
        stored(&f, &series).await["PlayCount"],
        0,
        "folders below untouched"
    );
    toggle(&f, Method::DELETE, "admin-token", &uri).await;
    for episode in &episodes {
        let data = stored(&f, episode).await;
        assert_eq!(
            (&data["Played"], &data["PlayCount"]),
            (&json!(false), &json!(0))
        );
    }
}

#[foxden_test_database::test]
async fn users_and_items_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = format!("/UserPlayedItems/{}", id(&f.heat));
    let (status, _) = common::send(&f, Method::POST, "erin-token", &heat, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "outside erin's libraries");
    let bluey = format!("/UserPlayedItems/{}", id(&f.bluey));
    toggle(&f, Method::POST, "erin-token", &bluey).await;
    assert_eq!(
        stored(&f, &f.bluey).await["Played"],
        false,
        "erin's own data"
    );
    let for_admin = format!("{bluey}?userId={}", f.users[0].simple());
    let (status, _) = common::send(&f, Method::POST, "erin-token", &for_admin, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let root = f
        .database
        .items()
        .ancestors(f.kids.id)
        .await
        .expect("ancestors")[0];
    let root_uri = format!("/UserPlayedItems/{}", root.as_uuid().simple());
    toggle(&f, Method::POST, "erin-token", &root_uri).await;
    let erin = f.database.user_data();
    let bluey_data = erin
        .get(f.users[1], &f.bluey.user_data_key)
        .await
        .expect("reads")
        .expect("marked");
    assert!(bluey_data.played, "below the root in erin's library");
    assert!(
        erin.get(f.users[1], &f.heat.user_data_key)
            .await
            .expect("reads")
            .is_none(),
        "not in libraries erin cannot see"
    );
    let (status, _) = common::send(&f, Method::POST, "key-token", &heat, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an API key names no user");
    let empty = "/UserPlayedItems/00000000000000000000000000000000";
    let (status, _) = common::post(&f, "admin-token", empty, &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn changes_at_once_keep_each_other(pool: PgPool) {
    let f = common::fixture(pool).await;
    let data_uri = format!("/UserItems/{}/UserData", id(&f.heat));
    let favourite = format!("/UserFavoriteItems/{}", id(&f.heat));
    for round in 1..=10_i64 {
        let position = json!({ "PlaybackPositionTicks": round * 100 });
        let (_, (status, body)) = tokio::join!(
            common::user_data(&f, "admin-token", &data_uri, Some(&position)),
            common::send(&f, Method::POST, "admin-token", &favourite, None),
        );
        assert_eq!(status, StatusCode::OK, "{body}");
        let dto = stored(&f, &f.heat).await;
        assert_eq!(dto["IsFavorite"], true, "round {round}: {dto}");
        assert_eq!(dto["PlaybackPositionTicks"], round * 100, "round {round}");
        common::send(&f, Method::DELETE, "admin-token", &favourite, None).await;
    }
}
