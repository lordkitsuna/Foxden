//! The rustpiped sync (P20.9c): a linked user's channels become series,
//! each year of videos a season, videos episodes, against a fake
//! rustpiped that pages its feed.

use crate::common;

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::Query;
use axum::extract::State;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use image::RgbImage;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

/// 2025-06-01, 2026-03-01 and 2026-04-01, in Unix milliseconds.
const JUNE_2025: i64 = 1_748_736_000_000;
const MARCH_2026: i64 = 1_772_323_200_000;
const APRIL_2026: i64 = 1_775_001_600_000;

/// Whether the fake still lists the second channel.
#[derive(Clone)]
struct Fake {
    address: String,
    second_channel: Arc<AtomicBool>,
    /// Whether the feed has found an older video late.
    late_video: Arc<AtomicBool>,
    /// Whether the fake's picture addresses have expired.
    pictures_gone: Arc<AtomicBool>,
}

fn video(fake: &Fake, channel: &str, id: &str, uploaded: i64, extra: &Value) -> Value {
    let mut item = json!({
        "service": "youtube", "channelId": channel, "id": id, "kind": "video",
        "title": format!("Video {id}"), "thumbnail": format!("{}/proxy/vi/{id}.png", fake.address),
        "shortDescription": format!("About {id}"), "duration": 61.5, "views": 3,
        "uploaded": uploaded, "discoveredAt": uploaded + 1000, "isShort": false,
        "membersOnly": null, "ageRestricted": null
    });
    for (key, value) in extra.as_object().expect("object") {
        item[key] = value.clone();
    }
    item
}

async fn subscriptions(State(fake): State<Fake>) -> Json<Value> {
    let mut channels = vec![
        json!({"service": "youtube", "id": "UC1", "name": "First Channel", "available": true,
               "avatar": format!("{}/proxy/ytc/one.png", fake.address)}),
        json!({"service": "twitch", "id": "12826", "name": "Streamer", "handle": "streamer"}),
    ];
    if fake.second_channel.load(Ordering::SeqCst) {
        channels.push(json!({"service": "youtube", "id": "UC2", "name": "Second Channel"}));
    }
    Json(Value::Array(channels))
}

async fn feed(State(fake): State<Fake>, Query(query): Query<HashMap<String, String>>) -> Response {
    let none = json!({});
    if query.contains_key("since") {
        return Json(json!({
            "items": [
                video(&fake, "UC1", "a", JUNE_2025, &none),
                video(&fake, "UC1", "b", APRIL_2026, &none),
                video(&fake, "UC1", "short", APRIL_2026, &json!({"isShort": true})),
                video(&fake, "UC1", "soon", APRIL_2026,
                      &json!({"kind": "upcoming", "scheduledStartMs": 4_102_444_800_000_i64})),
                video(&fake, "UC1", "premiered", APRIL_2026,
                      &json!({"kind": "upcoming", "uploaded": null, "scheduledStartMs": APRIL_2026 + 1000})),
                video(&fake, "UC1", "members", APRIL_2026, &json!({"membersOnly": true})),
                video(&fake, "UC9", "stranger", APRIL_2026, &none),
                {"service": "twitch", "channelId": "12826", "id": "live-1", "kind": "live",
                 "title": "Broadcast", "live": false, "startedMs": APRIL_2026, "discoveredAt": 5}
            ],
            "nextCursor": "c1"
        }))
        .into_response();
    }
    match query.get("cursor").map(String::as_str) {
        Some("c1") => {
            let mut items = vec![
                video(&fake, "UC1", "c", MARCH_2026, &none),
                video(&fake, "UC2", "d", MARCH_2026, &none),
            ];
            if fake.late_video.load(Ordering::SeqCst) {
                items.push(video(&fake, "UC1", "late", MARCH_2026 - 86_400_000, &none));
            }
            Json(json!({"items": items, "nextCursor": null})).into_response()
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_pixel(16, 9, image::Rgb([9, 8, 7]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    bytes.into_inner()
}

async fn fake_rustpiped() -> Fake {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let fake = Fake {
        address: format!("http://{}", listener.local_addr().expect("address")),
        second_channel: Arc::new(AtomicBool::new(true)),
        pictures_gone: Arc::new(AtomicBool::new(false)),
        late_video: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/x/subscriptions", routing::get(subscriptions))
        .route("/x/feed", routing::get(feed))
        .route(
            "/proxy/{*picture}",
            routing::get(|State(fake): State<Fake>| async move {
                if fake.pictures_gone.load(Ordering::SeqCst) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                ([(header::CONTENT_TYPE, "image/png")], png()).into_response()
            }),
        )
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    fake
}

fn json_body(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

/// Erin's items of `kinds` below `parent`, by name.
async fn items(f: &Fixture, parent: &str, kinds: &str) -> Vec<Value> {
    let uri = format!(
        "/Items?ParentId={parent}&Recursive=true&IncludeItemTypes={kinds}&SortBy=SortName&Fields=Overview,Path&IsMissing=false"
    );
    let (status, body) = common::get(f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    json_body(&body)["Items"].as_array().expect("items").clone()
}

fn names(items: &[Value]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

/// The status of erin's GET of `uri` (a body that is not text).
async fn status_of(f: &Fixture, uri: &str) -> StatusCode {
    let request = Request::builder()
        .uri(uri)
        .header(header::AUTHORIZATION, r#"MediaBrowser Token="erin-token""#)
        .body(Body::empty())
        .expect("request");
    f.app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
        .status()
}

/// The rustpiped sync task's id.
async fn sync_task(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks = json_body(&body);
    let task = tasks
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Key"] == "RustpipedSync")
        .expect("the sync task")
        .clone();
    assert_eq!(
        task["Name"], "Sync rustpiped subscriptions",
        "English, ours"
    );
    assert_eq!(
        task["Triggers"][0]["IntervalTicks"],
        15 * 60 * 10_000_000_i64,
        "every 15 minutes"
    );
    task["Id"].as_str().expect("id").to_owned()
}

/// Runs the task and waits until it completed.
async fn run_task(f: &Fixture, id: &str) {
    let uri = format!("/ScheduledTasks/Running/{id}");
    let (status, body) = common::post(f, "admin-token", &uri, &json!(null)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_, body) = common::get(f, "admin-token", &format!("/ScheduledTasks/{id}")).await;
        let task = json_body(&body);
        if task["State"] == "Idle" && !task["LastExecutionResult"].is_null() {
            assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
            return;
        }
    }
    panic!("the task did not finish");
}

#[jf_test_database::test]
async fn subscriptions_become_series_seasons_and_episodes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/rs/Rustpiped/Settings",
        &json!({"Address": fake.address}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let link = format!("/rs/Users/{erin}/Rustpiped");
    let (status, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = json_body(&body)["LibraryId"]
        .as_str()
        .expect("library")
        .to_owned();
    let task = sync_task(&f).await;
    // The link starts a sync; the task runs after it (one at a time).
    run_task(&f, &task).await;

    let series = items(&f, &library, "Series").await;
    assert_eq!(
        names(&series),
        ["First Channel", "Second Channel"],
        "YouTube channels"
    );
    let first = series[0]["Id"].as_str().expect("id").to_owned();
    let seasons = items(&f, &first, "Season").await;
    assert_eq!(names(&seasons), ["2025", "2026"], "a season per year");
    assert_eq!(seasons[1]["IndexNumber"], 2026);
    let episodes = items(&f, &first, "Episode").await;
    assert_eq!(
        names(&episodes),
        ["Video a", "Video c", "Video b", "Video premiered"],
        "by season and number; no Shorts, members-only or other channels' videos; a premiere once its time came"
    );
    let b = &episodes[2];
    assert_eq!(
        (&b["ParentIndexNumber"], &b["IndexNumber"]),
        (&json!(2026), &json!(2)),
        "numbered by upload within the year: {b}"
    );
    assert_eq!(b["RunTimeTicks"], 615_000_000);
    assert_eq!(b["Overview"], "About b");
    assert_eq!(b["SeriesName"], "First Channel");
    assert_eq!(b["PremiereDate"], "2026-04-01T00:00:00.0000000Z");
    assert!(
        b["Path"]
            .as_str()
            .expect("path")
            .starts_with("rustpiped://"),
        "{b}"
    );

    let picture = format!("/Items/{}/Images/Primary", b["Id"].as_str().expect("id"));
    fake.pictures_gone.store(true, Ordering::SeqCst);
    assert_eq!(
        status_of(&f, &picture).await,
        StatusCode::OK,
        "the thumbnail, fetched at sync, outlives rustpiped's address"
    );
    let (status, _) = common::get(&f, "admin-token", &format!("/Items/{first}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "erin's alone");

    let (status, body) = common::get(
        &f,
        "erin-token",
        &format!("/Items?ParentId={first}&Recursive=true&IncludeItemTypes=Episode&IsMissing=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        names(json_body(&body)["Items"].as_array().expect("items")),
        ["Video soon"],
        "a premiere to come: an unaired episode"
    );
    let b_id = b["Id"].as_str().expect("id").to_owned();
    let (status, _) = common::post(
        &f,
        "erin-token",
        &format!("/UserPlayedItems/{b_id}"),
        &json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    fake.second_channel.store(false, Ordering::SeqCst);
    fake.late_video.store(true, Ordering::SeqCst);
    run_task(&f, &task).await;
    let (_, body) = common::get(&f, "erin-token", &format!("/Items/{b_id}")).await;
    let renumbered = json_body(&body);
    assert_eq!(
        renumbered["IndexNumber"], 3,
        "a late, older video moved it on"
    );
    assert_eq!(
        renumbered["UserData"]["Played"], true,
        "its played state stayed with it"
    );
    let series = items(&f, &library, "Series").await;
    assert_eq!(names(&series), ["First Channel"], "unsubscribed: gone");
    let episodes = items(&f, &library, "Episode").await;
    assert_eq!(
        names(&episodes),
        [
            "Video a",
            "Video late",
            "Video c",
            "Video b",
            "Video premiered"
        ],
        "kept, not repeated"
    );
}
