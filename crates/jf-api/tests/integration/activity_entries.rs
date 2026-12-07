//! The activity log entries the server writes as Jellyfin's event
//! consumers do, read back through `/System/ActivityLog/Entries`.

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

/// A login by name from a new device.
async fn log_in(f: &Fixture, name: &str, password: &str) -> StatusCode {
    let request = Request::post("/Users/AuthenticateByName")
        .header(
            header::AUTHORIZATION,
            "MediaBrowser Client=\"Phone\", Device=\"Pixel\", DeviceId=\"pixel-1\", Version=\"3\"",
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"Username": name, "Pw": password}).to_string(),
        ))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let _ = body::to_bytes(response.into_body(), usize::MAX).await;
    status
}

/// The log's entries, newest first: (name, type, severity).
async fn entries(f: &Fixture) -> Vec<(String, String, String)> {
    let (status, text) = common::get(f, "admin-token", "/System/ActivityLog/Entries").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let page: Value = serde_json::from_str(&text).expect("JSON");
    page["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|entry| {
            let text = |field: &str| entry[field].as_str().unwrap_or_default().to_owned();
            (text("Name"), text("Type"), text("Severity"))
        })
        .collect()
}

/// Whether the log holds an entry named `name` of `kind`.
fn has(log: &[(String, String, String)], name: &str, kind: &str) -> bool {
    log.iter()
        .any(|(entry, entry_kind, _)| entry == name && entry_kind == kind)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn logins_sessions_and_playback_are_logged(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    // The fixture's users name no real provider; logins need it.
    sqlx::query(
        "UPDATE users SET authentication_provider_id =
         'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider'",
    )
    .execute(&pool)
    .await
    .expect("provider");
    assert_eq!(log_in(&f, "erin", "wrong").await, StatusCode::UNAUTHORIZED);
    assert_eq!(log_in(&f, "admin", "").await, StatusCode::OK);
    let log = entries(&f).await;
    assert!(
        has(
            &log,
            "Failed login attempt from erin",
            "AuthenticationFailed"
        ),
        "{log:?}"
    );
    let failed = log
        .iter()
        .find(|(_, kind, _)| kind == "AuthenticationFailed")
        .expect("failed");
    assert_eq!(failed.2, "Error");
    assert!(
        has(
            &log,
            "admin successfully authenticated",
            "AuthenticationSucceeded"
        ),
        "{log:?}"
    );
    assert!(
        has(&log, "admin is online from Pixel", "SessionStarted"),
        "{log:?}"
    );
    let heat = json!({"ItemId": f.heat.id.as_uuid().simple().to_string()});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing", &heat).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &heat).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let log = entries(&f).await;
    assert!(
        has(&log, "admin is playing Heat on Bench", "VideoPlayback"),
        "{log:?}"
    );
    assert!(
        has(
            &log,
            "admin has finished playing Heat on Bench",
            "VideoPlaybackStopped"
        ),
        "{log:?}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_changes_are_logged(pool: PgPool) {
    let f = common::fixture(pool).await;
    let new = json!({"Name": "fred", "Password": "secret"});
    let (status, text) = common::post(&f, "admin-token", "/Users/New", &new).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let fred: Value = serde_json::from_str(&text).expect("JSON");
    let id = fred["Id"].as_str().expect("id");
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Users/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let log = entries(&f).await;
    assert!(
        has(&log, "User fred has been created", "UserCreated"),
        "{log:?}"
    );
    assert!(
        has(
            &log,
            "Password has been changed for user fred",
            "UserPasswordChanged"
        ),
        "{log:?}"
    );
    assert!(
        has(&log, "User fred has been deleted", "UserDeleted"),
        "{log:?}"
    );
}
