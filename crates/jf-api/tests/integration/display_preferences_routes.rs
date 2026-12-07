//! `GET`/`POST /DisplayPreferences/{displayPreferencesId}` through the API
//! router.

use crate::common;

use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;
use jf_model::generated::objects::DisplayPreferencesDto;

/// A 200 response to `uri`, checked against the wire model.
async fn preferences(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<DisplayPreferencesDto>(&body).expect("a DisplayPreferencesDto");
    serde_json::from_str(&body).expect("JSON")
}

fn update() -> Value {
    json!({
        "Id": "ignored",
        "SortBy": "PremiereDate",
        "SortOrder": "Descending",
        "IndexBy": "productionyear",
        "RememberSorting": true,
        "ShowSidebar": true,
        "ShowBackdrop": false,
        "ScrollDirection": "Vertical",
        "CustomPrefs": {
            "homesection0": "nextup",
            "homesection1": "resume",
            "chromecastVersion": "Unstable",
            "skipForwardLength": "15000",
            "tvhome": "suggestions",
            "landing-abc": "movies",
            "landing-def": "nope",
            "theme": "dark"
        }
    })
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn defaults_before_any_update(pool: PgPool) {
    let f = common::fixture(pool).await;
    let dto = preferences(
        &f,
        "admin-token",
        "/DisplayPreferences/usersettings?client=emby",
    )
    .await;
    let id = jf_core::md5_guid("usersettings").hyphenated().to_string();
    let expected = json!({
        "Id": id,
        "Client": "emby",
        "SortBy": "SortName",
        "SortOrder": "Ascending",
        "RememberIndexing": false,
        "RememberSorting": false,
        "PrimaryImageHeight": 0,
        "PrimaryImageWidth": 0,
        "ScrollDirection": "Horizontal",
        "ShowBackdrop": true,
        "ShowSidebar": false,
        "CustomPrefs": {
            "chromecastVersion": "stable",
            "skipForwardLength": "30000",
            "skipBackLength": "10000",
            "enableNextVideoInfoOverlay": "False",
            "tvhome": null,
            "dashboardTheme": null
        }
    });
    assert_eq!(dto, expected);
    let guid = "6d3c8f3b5f0b4a6e9d1c2b3a4f5e6d7c";
    let dto = preferences(
        &f,
        "admin-token",
        &format!("/DisplayPreferences/{guid}?client=emby"),
    )
    .await;
    assert_eq!(
        dto["Id"], "6d3c8f3b-5f0b-4a6e-9d1c-2b3a4f5e6d7c",
        "a GUID id as is"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn updates_are_kept_per_user_view_and_client(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = "/DisplayPreferences/usersettings?client=emby";
    let (status, body) = common::post(&f, "admin-token", uri, &update()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let dto = preferences(&f, "admin-token", uri).await;
    assert_eq!(dto["SortBy"], "PremiereDate");
    assert_eq!(dto["SortOrder"], "Descending");
    assert_eq!(dto["IndexBy"], "ProductionYear");
    assert_eq!(
        (&dto["RememberSorting"], &dto["ShowSidebar"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(
        (&dto["ShowBackdrop"], &dto["ScrollDirection"]),
        (&json!(false), &json!("Vertical"))
    );
    let expected = json!({
        "homesection0": "nextup",
        "homesection1": "resume",
        "chromecastVersion": "unstable",
        "skipForwardLength": "15000",
        "skipBackLength": "10000",
        "enableNextVideoInfoOverlay": "True",
        "tvhome": "suggestions",
        "dashboardTheme": "",
        "landing-abc": "movies",
        "theme": "dark"
    });
    assert_eq!(dto["CustomPrefs"], expected);
    let other_client = preferences(
        &f,
        "admin-token",
        "/DisplayPreferences/usersettings?client=tv",
    )
    .await;
    assert_eq!(other_client["SortBy"], "SortName", "per client");
    let other_view = preferences(&f, "admin-token", "/DisplayPreferences/home?client=emby").await;
    assert_eq!(other_view["SortBy"], "SortName", "per view");
    let erin = preferences(&f, "erin-token", uri).await;
    assert_eq!(erin["SortBy"], "SortName", "per user");
    let mut less = update();
    less["CustomPrefs"] = json!({"homesection3": "livetv", "accent": "blue"});
    less["SortOrder"] = json!("Ascending");
    common::post(&f, "admin-token", uri, &less).await;
    let dto = preferences(&f, "admin-token", uri).await;
    assert_eq!(dto["CustomPrefs"]["homesection3"], "livetv");
    assert_eq!(dto["CustomPrefs"]["accent"], "blue");
    assert_eq!(dto["SortOrder"], "Ascending");
    assert!(
        dto["CustomPrefs"].get("homesection0").is_none()
            && dto["CustomPrefs"].get("theme").is_none(),
        "replaced, not merged: {dto}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn users_clients_and_bodies_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let erin = f.users[1].simple();
    let for_erin = format!("/DisplayPreferences/usersettings?client=emby&userId={erin}");
    let (status, _) = common::post(&f, "admin-token", &for_erin, &update()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let own = preferences(
        &f,
        "erin-token",
        "/DisplayPreferences/usersettings?client=emby",
    )
    .await;
    assert_eq!(
        own["SortBy"], "PremiereDate",
        "an administrator sets erin's"
    );
    let for_admin = format!(
        "/DisplayPreferences/usersettings?client=emby&userId={}",
        f.users[0].simple()
    );
    assert_eq!(
        common::get(&f, "erin-token", &for_admin).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = common::get(&f, "admin-token", "/DisplayPreferences/usersettings").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("The client field is required."), "{body}");
    let unknown =
        "/DisplayPreferences/usersettings?client=emby&userId=00000000000000000000000000000009";
    assert_eq!(
        common::post(&f, "admin-token", unknown, &update()).await.0,
        StatusCode::NO_CONTENT,
        "not stored"
    );
    let key_uri = "/DisplayPreferences/usersettings?client=emby";
    assert_eq!(
        common::post(&f, "key-token", key_uri, &update()).await.0,
        StatusCode::NO_CONTENT
    );
    let dto = preferences(&f, "key-token", key_uri).await;
    assert_eq!(dto["SortBy"], "SortName", "no user: not stored");
    let mut bad = update();
    bad["CustomPrefs"]["chromecastVersion"] = json!("beta");
    assert_eq!(
        common::post(&f, "admin-token", key_uri, &bad).await.0,
        StatusCode::BAD_REQUEST
    );
}
