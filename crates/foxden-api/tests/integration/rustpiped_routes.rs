//! `/foxden/Rustpiped/Settings` and `/foxden/Users/{userId}/Rustpiped`: linking
//! a user's rustpiped account against a fake rustpiped, and the library
//! only that user sees.

use crate::common;

use axum::Json;
use axum::Router;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use common::Fixture;

/// A rustpiped that knows the key `good-key`, and fails with 503 for
/// `busy-key`; its address.
async fn fake_rustpiped() -> String {
    let app = Router::new().route(
        "/x/subscriptions",
        routing::get(|headers: HeaderMap| async move {
            let key = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            match key {
                "Key good-key" => Json(json!([])).into_response(),
                "Key busy-key" => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                _ => (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "unauthorized", "message": "Unauthorized"})),
                )
                    .into_response(),
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

fn json_body(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

async fn view_names(f: &Fixture, token: &str) -> Vec<String> {
    let (status, body) = common::get(f, token, "/UserViews").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    common::names(&json_body(&body))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[foxden_test_database::test]
async fn administrators_name_the_instance(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", "/foxden/Rustpiped/Settings").await;
    assert_eq!(
        (status, json_body(&body)),
        (StatusCode::OK, json!({"Address": ""}))
    );
    for address in [
        "ftp://tube.test",
        "https://user:secret@tube.test",
        "nonsense",
    ] {
        let (status, body) = common::post(
            &f,
            "admin-token",
            "/foxden/Rustpiped/Settings",
            &json!({"Address": address}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{address}: {body}");
        assert!(!body.contains("secret"), "{body}");
    }
    let saved = json!({"Address": " https://tube.test/base "});
    let (status, _) = common::post(&f, "admin-token", "/foxden/Rustpiped/Settings", &saved).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = common::get(&f, "admin-token", "/foxden/Rustpiped/Settings").await;
    assert_eq!(
        json_body(&body),
        json!({"Address": "https://tube.test/base"}),
        "trimmed"
    );
    let (status, _) = common::get(&f, "erin-token", "/foxden/Rustpiped/Settings").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
}

#[foxden_test_database::test]
async fn a_linked_user_alone_sees_their_library(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (status, body) = common::get(&f, "erin-token", &link).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json_body(&body)["Available"], false, "no instance named");
    let (status, _) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing to link to");

    let address = fake_rustpiped().await;
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/foxden/Rustpiped/Settings",
        &json!({"Address": address}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for (key, expected) in [
        ("", StatusCode::BAD_REQUEST),
        ("wrong-key", StatusCode::BAD_REQUEST),
        ("busy-key", StatusCode::BAD_GATEWAY),
    ] {
        let (status, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": key})).await;
        assert_eq!(status, expected, "{key:?}: {body}");
    }
    let (status, body) = common::get(&f, "erin-token", &link).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&body)["Linked"],
        false,
        "refused keys are not kept"
    );

    let (status, body) =
        common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let linked = json_body(&body);
    assert_eq!(
        (&linked["Available"], &linked["Linked"]),
        (&json!(true), &json!(true))
    );
    assert!(!body.contains("good-key"), "the key is never sent back");
    let library = linked["LibraryId"].as_str().expect("a library").to_owned();

    assert_eq!(
        view_names(&f, "erin-token").await,
        ["Kids", "Subscriptions"]
    );
    assert_eq!(
        view_names(&f, "admin-token").await,
        ["Kids", "Movies"],
        "not even an administrator with every folder sees it"
    );
    let item = format!("/Items/{library}");
    let (status, _) = common::get(&f, "erin-token", &item).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = common::get(&f, "admin-token", &item).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::get(&f, "key-token", &item).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nor an API key");
    let (_, folders) = common::get(&f, "admin-token", "/Library/VirtualFolders").await;
    assert!(
        !folders.contains("Subscriptions"),
        "not managed as a folder: {folders}"
    );

    let (status, _) = common::get(
        &f,
        "erin-token",
        &format!("/foxden/Users/{admin}/Rustpiped"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another user's link");
    let (status, body) = common::get(&f, "admin-token", &link).await;
    assert_eq!(
        (status, json_body(&body)["Linked"].clone()),
        (StatusCode::OK, json!(true))
    );

    let (_, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    assert_eq!(
        json_body(&body)["LibraryId"],
        library.as_str(),
        "a new key keeps the library"
    );

    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &link, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(view_names(&f, "erin-token").await, ["Kids"]);
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &link, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not linked");
}

#[foxden_test_database::test]
async fn another_instance_unlinks_everyone(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let address = fake_rustpiped().await;
    let settings = "/foxden/Rustpiped/Settings";
    common::post(&f, "admin-token", settings, &json!({"Address": address})).await;
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (status, body) =
        common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = json_body(&body)["LibraryId"].clone();

    let below = json!({"Address": format!("{address}/base")});
    let (status, _) = common::post(&f, "admin-token", settings, &below).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = common::get(&f, "erin-token", &link).await;
    assert_eq!(
        json_body(&body)["Linked"],
        true,
        "another path on the same server keeps the link"
    );

    let other = fake_rustpiped().await;
    let (status, _) = common::post(&f, "admin-token", settings, &json!({"Address": other})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = common::get(&f, "erin-token", &link).await;
    assert_eq!(
        json_body(&body)["Linked"],
        false,
        "the key was for the old instance: {body}"
    );
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM rustpiped_accounts")
        .fetch_one(f.database.pool())
        .await
        .expect("count");
    assert_eq!(stored, 0, "no key is kept");
    let (status, body) =
        common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json_body(&body)["LibraryId"],
        library,
        "linking again keeps the library"
    );
}

#[foxden_test_database::test]
async fn a_deleted_user_takes_their_library(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let address = fake_rustpiped().await;
    common::post(
        &f,
        "admin-token",
        "/foxden/Rustpiped/Settings",
        &json!({"Address": address}),
    )
    .await;
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (_, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "good-key"})).await;
    let library: Uuid = json_body(&body)["LibraryId"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("a library");
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Users/{erin}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM items WHERE id = $1 OR top_parent_id = $1")
            .bind(library)
            .fetch_one(f.database.pool())
            .await
            .expect("count");
    assert_eq!(left, 0, "no orphaned folder for everyone to see");
    assert_eq!(view_names(&f, "admin-token").await, ["Kids", "Movies"]);
}
