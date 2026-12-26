//! SyncPlay over real WebSockets: a group plays together, a member that
//! falls behind catches up alone, every page of a device hears the
//! group, and a member coming back is told where the group is.

use std::time::Duration;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use chrono::DateTime;
use chrono::Utc;
use foxden_db::NewDevice;
use futures_util::StreamExt;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

use crate::web_socket;
use crate::web_socket::Fixture;
use crate::web_socket::Socket;

/// A user with a token and device `<name>-token`, `<name>-dev`.
pub(crate) async fn add_user(f: &Fixture, pool: &PgPool, name: &str) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            enable_all_folders)
         VALUES ($1, $2, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', true)",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    let token = format!("{name}-token");
    let device = format!("{name}-dev");
    f.state
        .database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: &token,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: &device,
        })
        .await
        .expect("device");
}

pub(crate) async fn post(f: &Fixture, token: &str, uri: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::post(uri)
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(crate) async fn open(f: &Fixture, name: &str) -> Socket {
    let query = format!("?api_key={name}-token&deviceId={name}-dev");
    let mut socket = web_socket::connect(f, &query).await;
    let first = web_socket::next_json(&mut socket).await;
    assert_eq!(first["MessageType"], "ForceKeepAlive", "bound: {first}");
    socket
}

/// The next SyncPlay message: ("Command:<kind>" or the update type, data).
pub(crate) async fn next_sync_play(socket: &mut Socket) -> (String, Value) {
    loop {
        let message = web_socket::next_json(socket).await;
        let data = message["Data"].clone();
        match message["MessageType"].as_str() {
            Some("SyncPlayCommand") => {
                return (
                    format!("Command:{}", data["Command"].as_str().unwrap_or_default()),
                    data,
                );
            }
            Some("SyncPlayGroupUpdate") => {
                return (
                    data["Type"].as_str().unwrap_or_default().to_owned(),
                    data["Data"].clone(),
                );
            }
            _ => {}
        }
    }
}

/// No SyncPlay message within `wait`.
async fn quiet(socket: &mut Socket, wait: Duration) {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let next = tokio::time::timeout_at(deadline, socket.next()).await;
        let Ok(Some(Ok(Message::Text(text)))) = next else {
            return;
        };
        let message: Value = serde_json::from_str(text.as_str()).expect("JSON");
        let kind = message["MessageType"].as_str().unwrap_or_default();
        assert!(
            !kind.starts_with("SyncPlay"),
            "nothing for this member: {message}"
        );
    }
}

fn time(value: &Value) -> DateTime<Utc> {
    value.as_str().expect("a time").parse().expect("RFC 3339")
}

/// The movie, once the scan has found it.
pub(crate) async fn movie(f: &Fixture) -> String {
    web_socket::add_movie_library(f).await;
    for _ in 0..100 {
        let request = Request::get("/Items?Recursive=true&IncludeItemTypes=Movie")
            .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
            .body(Body::empty())
            .expect("request");
        let response = f.app.clone().oneshot(request).await.expect("infallible");
        let bytes = body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let list: Value = serde_json::from_slice(&bytes).expect("JSON");
        if list["TotalRecordCount"] == 1 {
            return web_socket::only_id(f, "Movie").await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the scan found no movie");
}

#[foxden_test_database::test]
async fn members_keep_in_step_over_real_sockets(pool: PgPool) {
    let f = web_socket::fixture(pool.clone()).await;
    tokio::spawn(foxden_api::run_sync_play(
        f.state.clone(),
        CancellationToken::new(),
    ));
    add_user(&f, &pool, "bea").await;
    let heat = movie(&f).await;
    let mut admin = open(&f, "admin").await;
    let mut bea = open(&f, "bea").await;

    let (status, group) = post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": "film"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    assert_eq!(next_sync_play(&mut admin).await.0, "GroupJoined");
    assert_eq!(
        next_sync_play(&mut admin).await.0,
        "Command:Stop",
        "an idle group"
    );
    let (status, _) = post(
        &f,
        "bea-token",
        "/SyncPlay/Join",
        &json!({"GroupId": group["GroupId"]}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(next_sync_play(&mut bea).await.0, "GroupJoined");
    assert_eq!(
        next_sync_play(&mut bea).await.0,
        "Command:Stop",
        "an idle group"
    );
    assert_eq!(
        next_sync_play(&mut admin).await,
        ("UserJoined".to_owned(), json!("bea"))
    );

    let queue = json!({"PlayingQueue": [heat], "PlayingItemPosition": 0, "StartPositionTicks": 0});
    post(&f, "admin-token", "/SyncPlay/SetNewQueue", &queue).await;
    assert_eq!(next_sync_play(&mut bea).await.0, "PlayQueue");
    let (kind, update) = next_sync_play(&mut admin).await;
    assert_eq!(kind, "PlayQueue");
    let entry = update["Playlist"][0]["PlaylistItemId"].clone();

    let report = |position: i64, playing: bool| json!({"When": Utc::now().to_rfc3339(), "PositionTicks": position, "IsPlaying": playing, "PlaylistItemId": entry});
    post(&f, "admin-token", "/SyncPlay/Ready", &report(0, false)).await;
    assert_eq!(
        next_sync_play(&mut admin).await.0,
        "Command:Pause",
        "waits for bea"
    );
    post(&f, "bea-token", "/SyncPlay/Ready", &report(0, false)).await;
    let (_, start) = next_sync_play(&mut admin).await;
    let (_, start_bea) = next_sync_play(&mut bea).await;
    assert_eq!(start["Command"], "Unpause");
    assert_eq!(start["When"], start_bea["When"], "one start for both");
    assert_eq!(next_sync_play(&mut admin).await.1["State"], "Playing");
    assert_eq!(next_sync_play(&mut bea).await.1["State"], "Playing");

    // Two seconds into the film bea reports playing from the start: it
    // alone is sent ahead of the group.
    let started = time(&start["When"]);
    tokio::time::sleep(
        (started - Utc::now()).to_std().unwrap_or_default() + Duration::from_secs(2),
    )
    .await;
    post(&f, "bea-token", "/SyncPlay/Ready", &report(0, true)).await;
    let (kind, seek) = next_sync_play(&mut bea).await;
    assert_eq!(kind, "Command:Seek", "{seek}");
    let target = seek["PositionTicks"].as_i64().expect("a position");
    let group_now = (Utc::now() - started).num_milliseconds() * 10_000;
    assert!(
        target > group_now,
        "ahead of the group: {target} vs {group_now}"
    );
    post(&f, "bea-token", "/SyncPlay/Ready", &report(target, false)).await;
    let (kind, unpause) = next_sync_play(&mut bea).await;
    assert_eq!(kind, "Command:Unpause");
    assert!(
        time(&unpause["When"]) > Utc::now(),
        "started when the group gets there"
    );
    quiet(&mut admin, Duration::from_millis(500)).await;

    // A second page of bea's device hears the group too.
    let mut bea_again = open(&f, "bea").await;
    post(
        &f,
        "admin-token",
        "/SyncPlay/SetRepeatMode",
        &json!({"Mode": "RepeatAll"}),
    )
    .await;
    assert_eq!(next_sync_play(&mut bea).await.0, "PlayQueue");
    assert_eq!(next_sync_play(&mut bea_again).await.0, "PlayQueue");
    assert_eq!(next_sync_play(&mut admin).await.0, "PlayQueue");

    // bea's session ends and comes back: told where the paused group is,
    // and the admin never hears it left.
    post(&f, "admin-token", "/SyncPlay/Pause", &Value::Null).await;
    let (_, pause) = next_sync_play(&mut admin).await;
    drop(bea);
    drop(bea_again);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut bea = open(&f, "bea").await;
    let (kind, resync) = next_sync_play(&mut bea).await;
    assert_eq!(kind, "Command:Pause");
    assert_eq!(resync["PositionTicks"], pause["PositionTicks"]);
    let mut rest = Vec::new();
    while let Ok(Some(Ok(Message::Text(text)))) =
        tokio::time::timeout(Duration::from_millis(500), admin.next()).await
    {
        rest.push(text.to_string());
    }
    assert!(
        rest.iter().all(|text| !text.contains("UserLeft")),
        "{rest:?}"
    );
}
