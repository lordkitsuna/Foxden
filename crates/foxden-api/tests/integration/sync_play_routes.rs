//! SyncPlay through the API router: groups, permissions, library access,
//! and the messages members' sockets (channels standing in) receive.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_api::Outgoing;
use foxden_api::SocketOwner;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;

use common::Fixture;

/// A user's session (made by a request), with a stand-in socket.
struct Member {
    token: &'static str,
    received: Receiver<Outgoing>,
}

async fn member(f: &Fixture, name: &str, token: &'static str) -> Member {
    let (status, text) = common::send(f, Method::POST, token, "/Sessions/Capabilities", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let sessions: Value =
        serde_json::from_str(&common::get(f, "admin-token", "/Sessions").await.1).expect("JSON");
    let session = sessions
        .as_array()
        .expect("a list")
        .iter()
        .find(|session| session["UserName"] == name)
        .and_then(|session| session["Id"].as_str())
        .expect("the user's session")
        .to_owned();
    let (outgoing, received) = mpsc::channel(64);
    f.session_sockets
        .attach(&f.sessions, &session, SocketOwner::default(), outgoing)
        .expect("the session exists");
    Member { token, received }
}

impl Member {
    /// The messages received since the last call: (type, data).
    fn messages(&mut self) -> Vec<(String, Value)> {
        let mut messages = Vec::new();
        while let Ok(Outgoing::Text(text)) = self.received.try_recv() {
            let message: Value = serde_json::from_str(&text).expect("JSON");
            let data = &message["Data"];
            let kind = match message["MessageType"].as_str() {
                Some("SyncPlayCommand") => {
                    format!("Command:{}", data["Command"].as_str().unwrap_or_default())
                }
                Some("SyncPlayGroupUpdate") => data["Type"].as_str().unwrap_or_default().to_owned(),
                _ => continue,
            };
            let data = if kind.starts_with("Command:") {
                data.clone()
            } else {
                data["Data"].clone()
            };
            messages.push((kind, data));
        }
        messages
    }

    fn kinds(&mut self) -> Vec<String> {
        self.messages().into_iter().map(|(kind, _)| kind).collect()
    }

    async fn post(&self, f: &Fixture, path: &str, body: &Value) -> StatusCode {
        let (status, text) = common::post(f, self.token, path, body).await;
        assert!(
            status.is_success() || status.is_client_error(),
            "{path}: {status} {text}"
        );
        status
    }
}

fn guid(item: &foxden_core::Item) -> String {
    item.id.as_uuid().simple().to_string()
}

#[foxden_test_database::test]
async fn a_group_plays_together(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut admin = member(&f, "admin", "admin-token").await;
    let mut erin = member(&f, "erin", "erin-token").await;

    let (status, text) = common::post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": " Movie night "}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let info: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(info["GroupName"], "Movie night");
    assert_eq!(info["State"], "Idle");
    assert_eq!(info["Participants"], json!(["admin"]));
    let group_id = info["GroupId"].clone();
    assert_eq!(admin.kinds(), ["GroupJoined", "Command:Stop"]);

    let status = erin
        .post(&f, "/SyncPlay/Join", &json!({"GroupId": group_id}))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(erin.kinds(), ["GroupJoined", "Command:Stop"]);
    assert_eq!(admin.messages(), [("UserJoined".to_owned(), json!("erin"))]);

    // Heat is not in erin's libraries: the queue stays, the admin hears why.
    let heat =
        json!({"PlayingQueue": [guid(&f.heat)], "PlayingItemPosition": 0, "StartPositionTicks": 0});
    assert_eq!(
        admin.post(&f, "/SyncPlay/SetNewQueue", &heat).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(admin.kinds(), ["LibraryAccessDenied"]);
    assert!(erin.messages().is_empty());

    let bluey = json!({"PlayingQueue": [guid(&f.bluey)], "PlayingItemPosition": 0, "StartPositionTicks": 0});
    admin.post(&f, "/SyncPlay/SetNewQueue", &bluey).await;
    let queue = erin.messages();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].0, "PlayQueue");
    assert_eq!(queue[0].1["Reason"], "NewPlaylist");
    let entry = queue[0].1["Playlist"][0]["PlaylistItemId"].clone();
    admin.messages();

    let ready = |when: &str| json!({"When": when, "PositionTicks": 0, "IsPlaying": false, "PlaylistItemId": entry});
    let now = chrono::Utc::now().to_rfc3339();
    admin.post(&f, "/SyncPlay/Ready", &ready(&now)).await;
    assert_eq!(admin.kinds(), ["Command:Pause"], "waits for erin");
    erin.post(&f, "/SyncPlay/Ready", &ready(&now)).await;
    let to_admin = admin.messages();
    let to_erin = erin.messages();
    assert_eq!(to_admin[0].0, "Command:Unpause");
    assert_eq!(
        to_admin[0].1["When"], to_erin[0].1["When"],
        "the same start"
    );
    assert_eq!(to_admin[1].1["State"], "Playing");

    let (status, text) = common::get(
        &f,
        "admin-token",
        &format!("/SyncPlay/{}", group_id.as_str().expect("an id")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("\"Playing\""), "{text}");

    assert_eq!(
        erin.post(&f, "/SyncPlay/Leave", &Value::Null).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(erin.kinds(), ["GroupLeft"]);
    assert_eq!(admin.messages(), [("UserLeft".to_owned(), json!("erin"))]);
    assert_eq!(
        erin.post(&f, "/SyncPlay/Leave", &Value::Null).await,
        StatusCode::FORBIDDEN,
        "no longer in a group"
    );
}

#[foxden_test_database::test]
async fn sync_play_access_follows_the_user_setting(pool: PgPool) {
    let f = common::fixture(pool).await;
    let _admin = member(&f, "admin", "admin-token").await;
    let set_access = async |access: &str| {
        sqlx::query("UPDATE users SET sync_play_access = $1 WHERE username = 'erin'")
            .bind(access)
            .execute(f.database.pool())
            .await
            .expect("saved");
    };
    let (status, text) = common::post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": "g"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let group_id: Value = serde_json::from_str::<Value>(&text).expect("JSON")["GroupId"].clone();

    set_access("JoinGroups").await;
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/SyncPlay/New",
        &json!({"GroupName": "h"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "joining only");
    let (status, text) = common::get(&f, "erin-token", "/SyncPlay/List").await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("\"g\""), "an empty queue is anyone's: {text}");
    let (status, _) = common::post(&f, "erin-token", "/SyncPlay/Pause", &Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "not in a group");

    set_access("None").await;
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/SyncPlay/Join",
        &json!({"GroupId": group_id}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::get(&f, "erin-token", "/SyncPlay/List").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, text) = common::send(&f, Method::GET, "", "/GetUtcTime", None).await;
    assert_eq!(status, StatusCode::OK, "anonymous");
    assert!(text.contains("RequestReceptionTime"), "{text}");
}

#[foxden_test_database::test]
async fn the_settings_apply_to_groups(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, text) = common::get(&f, "admin-token", "/foxden/SyncPlay/Settings").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("JSON"),
        json!({"WaitForEveryone": false})
    );
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/foxden/SyncPlay/Settings",
        &json!({"WaitForEveryone": true}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/foxden/SyncPlay/Settings",
        &json!({"WaitForEveryone": true}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, text) = common::get(&f, "admin-token", "/foxden/SyncPlay/Settings").await;
    assert!(text.contains("true"), "{text}");
}

#[foxden_test_database::test]
async fn long_names_and_odd_pings_are_tamed(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = member(&f, "admin", "admin-token").await;
    let name = "ä".repeat(1000);
    let (status, text) = common::post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": name}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let info: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(
        info["GroupName"].as_str().map(|name| name.chars().count()),
        Some(256),
        "cut to 256 characters"
    );
    for ping in [i64::MIN, -1, i64::MAX] {
        let status = admin
            .post(&f, "/SyncPlay/Ping", &json!({"Ping": ping}))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{ping}");
    }
}
