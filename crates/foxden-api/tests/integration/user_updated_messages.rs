//! `UserUpdated` (Jellyfin's `UserUpdatedNotifier`): after a rename the
//! user's sessions get the user's `UserDto`; other users' sessions get
//! nothing, and a configuration or policy change sends none (only
//! Jellyfin's `RenameUser` publishes it).

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_api::Outgoing;
use foxden_api::SocketOwner;
use serde_json::Value;
use sqlx::PgPool;
use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;
use uuid::Uuid;

use common::Fixture;

/// The session of `token`'s user `name`, with a stand-in socket opened
/// for `user_id`.
async fn session(f: &Fixture, token: &str, name: &str, user_id: Uuid) -> Receiver<Outgoing> {
    let (status, text) = common::send(f, Method::POST, token, "/Sessions/Capabilities", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (status, text) = common::get(f, "admin-token", "/Sessions").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let list: Value = serde_json::from_str(&text).expect("JSON");
    let session = list
        .as_array()
        .and_then(|sessions| sessions.iter().find(|session| session["UserName"] == name))
        .and_then(|session| session["Id"].as_str())
        .unwrap_or_else(|| panic!("{name}'s session: {list}"))
        .to_owned();
    let (outgoing, received) = mpsc::channel(64);
    let owner = SocketOwner {
        token: Some(token),
        user_id: Some(user_id),
    };
    f.session_sockets
        .attach(&f.sessions, &session, owner, outgoing)
        .expect("the session exists");
    received
}

/// What the socket was sent so far: the messages, then whether it was
/// told to close.
fn drain(received: &mut Receiver<Outgoing>) -> (Vec<Value>, bool) {
    let mut messages = Vec::new();
    let mut closed = false;
    while let Ok(outgoing) = received.try_recv() {
        match outgoing {
            Outgoing::Text(text) => {
                assert!(!closed, "nothing after the close: {text}");
                messages.push(serde_json::from_str(&text).expect("JSON"));
            }
            Outgoing::Close => closed = true,
        }
    }
    (messages, closed)
}

/// The `UserUpdated` messages among `messages`.
fn user_updated(messages: &[Value]) -> Vec<&Value> {
    messages
        .iter()
        .filter(|message| message["MessageType"] == "UserUpdated")
        .collect()
}

async fn me(f: &Fixture) -> Value {
    let (status, text) = common::get(f, "admin-token", "/Users/Me").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    serde_json::from_str(&text).expect("JSON")
}

#[foxden_test_database::test]
async fn the_users_sessions_hear_of_a_rename(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let mut admin_socket = session(&f, "admin-token", "admin", admin).await;
    let mut erin_socket = session(&f, "erin-token", "erin", erin).await;
    let admin_id = admin.simple().to_string();
    let user = me(&f).await;

    let uri = format!("/Users/Configuration?userId={admin_id}");
    let (status, text) = common::post(&f, "admin-token", &uri, &user["Configuration"]).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (messages, closed) = drain(&mut admin_socket);
    assert!(user_updated(&messages).is_empty(), "{messages:?}");
    assert!(!closed, "a configuration change keeps the socket");

    let uri = format!("/Users?userId={admin_id}");
    let (status, text) = common::post(&f, "admin-token", &uri, &user).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (messages, _) = drain(&mut admin_socket);
    assert!(
        user_updated(&messages).is_empty(),
        "no rename: {messages:?}"
    );

    let mut renamed = user.clone();
    renamed["Name"] = Value::from("boss");
    let uri = format!("/Users?userId={admin_id}");
    let (status, text) = common::post(&f, "admin-token", &uri, &renamed).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (messages, _) = drain(&mut admin_socket);
    let updated = user_updated(&messages);
    assert_eq!(updated.len(), 1, "{messages:?}");
    assert_eq!(updated[0]["Data"]["Id"], admin_id.as_str());
    assert_eq!(updated[0]["Data"]["Name"], "boss", "the new name");
    assert!(updated[0]["Data"]["Policy"].is_object(), "the UserDto");
    assert!(
        updated[0]["MessageId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{updated:?}"
    );

    let uri = format!("/Users/{admin_id}/Policy");
    let (status, text) = common::post(&f, "admin-token", &uri, &user["Policy"]).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (messages, closed) = drain(&mut admin_socket);
    assert!(user_updated(&messages).is_empty(), "{messages:?}");
    assert!(closed, "a policy change closes the socket");

    let (messages, _) = drain(&mut erin_socket);
    assert!(
        user_updated(&messages).is_empty(),
        "another user's sessions hear nothing: {messages:?}"
    );
}
