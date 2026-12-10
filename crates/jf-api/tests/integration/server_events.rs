//! P19.2a: the server events plugins follow (ADR 0061), published where
//! the server sees them.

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

/// The events published so far, as plugins read them.
fn published(f: &Fixture) -> Vec<Value> {
    let subscription = f.events.subscribe(Some(0));
    assert!(!subscription.missed, "every event is kept");
    let mut events = Vec::new();
    for record in subscription.backlog {
        events.push(serde_json::to_value(record.as_ref()).expect("serializes"));
    }
    events
}

/// The events of `kind`.
fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["Type"] == kind)
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn sign_ins_and_users_are_published(pool: PgPool) {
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

    let events = published(&f);
    let failure = of_type(&events, "AuthenticationFailure");
    assert_eq!(failure.len(), 1, "{events:?}");
    assert_eq!(failure[0]["Data"]["UserName"], "erin");
    assert_eq!(failure[0]["Data"]["UserId"], Value::Null);
    let success = of_type(&events, "AuthenticationSuccess");
    assert_eq!(success[0]["Data"]["UserName"], "admin");
    assert_eq!(success[0]["Data"]["DeviceName"], "Pixel");
    assert_eq!(success[0]["Data"]["Client"], "Phone");
    let started = of_type(&events, "SessionStart");
    assert!(
        started
            .iter()
            .any(|event| event["Data"]["DeviceName"] == "Pixel"),
        "{events:?}"
    );
    for kind in ["UserCreated", "UserPasswordChanged", "UserDeleted"] {
        let found = of_type(&events, kind);
        assert_eq!(found.len(), 1, "{kind}: {events:?}");
        assert_eq!(found[0]["Data"]["UserName"], "fred");
        assert_eq!(found[0]["Data"]["UserId"], id.replace('-', ""));
    }
    let numbers: Vec<u64> = events
        .iter()
        .map(|event| event["Sequence"].as_u64().expect("a number"))
        .collect();
    let expected: Vec<u64> = (1..=numbers.len() as u64).collect();
    assert_eq!(numbers, expected, "numbered in order from 1");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn playback_and_user_data_are_published(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.heat.id.as_uuid().simple().to_string();
    let start = json!({"ItemId": heat, "PlaySessionId": "play-1"});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing", &start).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let progress = json!({"ItemId": heat, "PositionTicks": 600_000_000_i64, "IsPaused": true});
    let (status, _) =
        common::post(&f, "admin-token", "/Sessions/Playing/Progress", &progress).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let stop = json!({"ItemId": heat, "PositionTicks": 900_000_000_i64});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/UserFavoriteItems/{heat}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let events = published(&f);
    let start = of_type(&events, "PlaybackStart");
    assert_eq!(start.len(), 1, "{events:?}");
    assert_eq!(start[0]["Data"]["ItemId"], heat.as_str());
    assert_eq!(start[0]["Data"]["ItemName"], "Heat");
    assert_eq!(start[0]["Data"]["PlaySessionId"], "play-1");
    assert_eq!(start[0]["Data"]["UserName"], "admin");
    let progress = of_type(&events, "PlaybackProgress");
    assert_eq!(progress[0]["Data"]["PositionTicks"], 600_000_000_i64);
    assert_eq!(progress[0]["Data"]["IsPaused"], true);
    let stop = of_type(&events, "PlaybackStop");
    assert_eq!(stop[0]["Data"]["PositionTicks"], 900_000_000_i64);
    let reasons: Vec<&Value> = of_type(&events, "UserDataSaved")
        .iter()
        .map(|event| &event["Data"]["SaveReason"])
        .collect();
    assert_eq!(
        reasons,
        [
            "PlaybackStart",
            "PlaybackProgress",
            "PlaybackFinished",
            "UpdateUserRating"
        ],
        "{events:?}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn edits_and_logouts_are_published(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.heat.id.as_uuid().simple().to_string();
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/UserPlayedItems/{heat}"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, text) = common::get(&f, "admin-token", &format!("/Items/{heat}")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let mut dto: Value = serde_json::from_str(&text).expect("JSON");
    dto["Name"] = json!("Heat (Director's Cut)");
    let (status, text) = common::post(&f, "admin-token", &format!("/Items/{heat}"), &dto).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (status, text) = common::get(&f, "admin-token", "/Users/Me").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let me: Value = serde_json::from_str(&text).expect("JSON");
    let admin = me["Id"].as_str().expect("id");
    let (status, text) = common::post(
        &f,
        "admin-token",
        &format!("/Users/{admin}/Policy"),
        &me["Policy"],
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    // A playback report opens the token's session.
    let start = json!({"ItemId": heat});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing", &start).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Logout", &json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let events = published(&f);
    let saved = of_type(&events, "UserDataSaved");
    assert_eq!(saved[0]["Data"]["SaveReason"], "TogglePlayed", "{events:?}");
    let updated = of_type(&events, "ItemUpdated");
    assert_eq!(updated.len(), 1, "{events:?}");
    assert_eq!(updated[0]["Data"]["Name"], "Heat (Director's Cut)");
    assert_eq!(updated[0]["Data"]["Id"], heat.as_str());
    let user = of_type(&events, "UserUpdated");
    assert_eq!(user.len(), 1, "{events:?}");
    assert_eq!(user[0]["Data"]["UserName"], "admin");
    let ended = of_type(&events, "SessionEnd");
    assert_eq!(ended.len(), 1, "{events:?}");
    assert_eq!(ended[0]["Data"]["UserName"], "admin");
}
