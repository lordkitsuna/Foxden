//! The WebSocket (`/socket`): authentication, keep-alive and the
//! session it binds, over a real connection.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_api::SessionSockets;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

/// A server listening on a local port, with an administrator signed in
/// as `admin-token` (also used by `example_plugin`).
pub struct Fixture {
    pub app: Router,
    pub state: AppState,
    /// `127.0.0.1:<port>`.
    pub address: String,
    _dirs: TempDir,
}

pub async fn fixture(pool: PgPool) -> Fixture {
    fixture_with_grace(pool, Duration::ZERO).await
}

/// The same, with sessions ending `grace` after their last socket.
async fn fixture_with_grace(pool: PgPool, grace: Duration) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    // The server's folders apart from the media (`add_movie_library`):
    // a library inside them is refused.
    let server_dir = dirs.path().join("server");
    std::fs::create_dir(&server_dir).expect("server folder");
    let config = Arc::new(ConfigStore::open(&server_dir).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    // Library changes are sent at once.
    server.library_update_duration = 0;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let admin = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            is_administrator)
         VALUES ($1, 'admin', 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', true)",
    )
    .bind(admin)
    .execute(&pool)
    .await
    .expect("user");
    database
        .devices()
        .create(&NewDevice {
            user_id: admin,
            access_token: "admin-token",
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: "admin-dev",
        })
        .await
        .expect("device");
    let mut state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(&server_dir)),
    );
    state.session_sockets = Arc::new(SessionSockets::with_grace(grace));
    spawn_background_tasks(&state);
    let app = foxden_server::app(state.clone(), &server_dir.join("web"));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address").to_string();
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await });
    Fixture {
        app,
        state,
        address,
        _dirs: dirs,
    }
}

/// The scan loop and the notifiers, as the server runs them (they end
/// with the test runtime).
fn spawn_background_tasks(state: &AppState) {
    let scans = Arc::clone(&state.scans);
    tokio::spawn(async move {
        scans.run(None, CancellationToken::new()).await;
    });
    tokio::spawn(foxden_api::run_server_notifications(
        state.clone(),
        CancellationToken::new(),
    ));
}

pub(crate) type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect(f: &Fixture, query: &str) -> Socket {
    let url = format!("ws://{}/socket{query}", f.address);
    tokio_tungstenite::connect_async(url)
        .await
        .expect("connects")
        .0
}

pub(crate) async fn next_json(socket: &mut Socket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("a message in time")
            .expect("open")
            .expect("readable");
        if let Message::Text(text) = message {
            return serde_json::from_str(text.as_str()).expect("JSON");
        }
    }
}

async fn sessions(f: &Fixture) -> Vec<Value> {
    let request = Request::get("/Sessions")
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::OK, "GET /Sessions");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let list: Value = serde_json::from_slice(&bytes).expect("JSON");
    list.as_array().expect("list").clone()
}

/// The administrator's socket, once bound to its session (the server
/// sends `ForceKeepAlive` after that).
async fn connect_admin(f: &Fixture) -> Socket {
    let mut socket = connect(f, "?api_key=admin-token&deviceId=admin-dev").await;
    let first = next_json(&mut socket).await;
    assert_eq!(first["MessageType"], "ForceKeepAlive", "bound: {first}");
    socket
}

/// The next message of `message_type`, skipping others.
async fn next_of_type(socket: &mut Socket, message_type: &str) -> Value {
    loop {
        let message = next_json(socket).await;
        if message["MessageType"] == message_type {
            return message;
        }
    }
}

/// The ids of the items the sessions of the next `Sessions` lists play,
/// until `wanted` holds of them: a periodic list sent before a report
/// was applied may come first. At most five lists.
async fn sessions_until(socket: &mut Socket, wanted: impl Fn(&[&str]) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..5 {
        last = next_of_type(socket, "Sessions").await;
        let playing: Vec<&str> = last["Data"]
            .as_array()
            .expect("sessions")
            .iter()
            .filter_map(|session| session["NowPlayingItem"]["Id"].as_str())
            .collect();
        if wanted(&playing) {
            return last;
        }
    }
    panic!("no such session list: {last}");
}

/// An administrator's request; the status and the JSON answer (null for
/// none).
async fn call(f: &Fixture, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
    let response = f
        .app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A movie library holding "Heat (1995)", scanned; the library's folder.
pub(crate) async fn add_movie_library(f: &Fixture) -> std::path::PathBuf {
    let folder = f._dirs.path().join("films");
    let movie = folder.join("Heat (1995)/Heat (1995).mkv");
    std::fs::create_dir_all(movie.parent().expect("parent")).expect("movie folder");
    std::fs::write(&movie, "x").expect("movie file");
    let uri = format!(
        "/Library/VirtualFolders?name=Movies&collectionType=movies&paths={}",
        folder.display()
    );
    let added = call(f, "POST", &uri, None).await.0;
    assert_eq!(added, StatusCode::NO_CONTENT, "library added");
    let refreshed = call(f, "POST", "/Library/Refresh", None).await.0;
    assert_eq!(refreshed, StatusCode::NO_CONTENT, "scanned");
    folder
}

/// The id (`N` format) of the one library.
async fn library_id(f: &Fixture) -> String {
    let (status, folders) = call(f, "GET", "/Library/VirtualFolders", None).await;
    assert_eq!(status, StatusCode::OK, "libraries");
    let id = folders[0]["ItemId"].as_str().expect("library id");
    id.replace('-', "")
}

/// The id of the one item of `kind`.
pub(crate) async fn only_id(f: &Fixture, kind: &str) -> String {
    let uri = format!("/Items?Recursive=true&IncludeItemTypes={kind}");
    let (status, list) = call(f, "GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "items");
    let items = list["Items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "one {kind}: {list}");
    items[0]["Id"].as_str().expect("id").to_owned()
}

fn is_message_id(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|id| id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()))
}

#[foxden_test_database::test]
async fn a_socket_needs_a_token(pool: PgPool) {
    let f = fixture(pool).await;
    let url = format!("ws://{}/socket?api_key=wrong&deviceId=x", f.address);
    match tokio_tungstenite::connect_async(url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        other => panic!("refused with 403, got {other:?}"),
    }
}

#[foxden_test_database::test]
async fn keep_alive_and_the_bound_session(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect(&f, "?api_key=admin-token&deviceId=admin-dev").await;
    let force = next_json(&mut socket).await;
    assert_eq!(force["MessageType"], "ForceKeepAlive");
    assert_eq!(force["Data"], 60);
    assert!(is_message_id(&force["MessageId"]), "{force}");
    socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    let reply = next_json(&mut socket).await;
    assert_eq!(reply["MessageType"], "KeepAlive");
    assert!(is_message_id(&reply["MessageId"]), "{reply}");
    assert_eq!(
        reply.as_object().map(serde_json::Map::len),
        Some(2),
        "{reply}"
    );

    let listed = sessions(&f).await;
    let session = listed
        .iter()
        .find(|session| session["DeviceId"] == "admin-dev")
        .expect("the socket's session");
    assert_eq!(session["IsActive"], true);
    assert_eq!(
        session["SupportsRemoteControl"], false,
        "the client did not report media control"
    );
    let id = session["Id"].as_str().expect("id").to_owned();
    assert_eq!(f.state.session_sockets.open_count(&id), 1);
    let request = Request::post(format!(
        "/Sessions/Capabilities?id={id}&supportsMediaControl=true"
    ))
    .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
    .body(Body::empty())
    .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let controlled = sessions(&f).await;
    let session = controlled
        .iter()
        .find(|session| session["Id"] == id.as_str())
        .expect("still there");
    assert_eq!(session["SupportsMediaControl"], true);
    assert_eq!(session["SupportsRemoteControl"], true);

    assert!(
        f.state
            .session_sockets
            .send(&id, r#"{"MessageType":"Test"}"#.to_owned())
    );
    assert_eq!(next_json(&mut socket).await["MessageType"], "Test");

    socket.close(None).await.expect("closed");
    for _ in 0..50 {
        if f.state.session_sockets.open_count(&id) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(f.state.session_sockets.open_count(&id), 0);
    let after = sessions(&f).await;
    assert!(
        after.iter().all(|session| session["Id"] != id.as_str()),
        "the session ends with its last socket: {after:?}"
    );
}

/// The session of `device`, if listed.
async fn session_of(f: &Fixture, device: &str) -> Option<Value> {
    sessions(f)
        .await
        .into_iter()
        .find(|session| session["DeviceId"] == device)
}

#[foxden_test_database::test]
async fn a_reconnect_within_the_grace_keeps_the_session(pool: PgPool) {
    let grace = Duration::from_millis(600);
    let f = fixture_with_grace(pool, grace).await;
    let query = "?api_key=admin-token&deviceId=admin-dev";
    let mut socket = connect(&f, query).await;
    assert_eq!(
        next_json(&mut socket).await["MessageType"],
        "ForceKeepAlive"
    );
    let id = session_of(&f, "admin-dev").await.expect("listed")["Id"].clone();

    // A page reload: the socket closes and the next page opens another.
    socket.close(None).await.expect("closed");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut again = connect(&f, query).await;
    assert_eq!(next_json(&mut again).await["MessageType"], "ForceKeepAlive");
    tokio::time::sleep(grace * 2).await;
    let kept = session_of(&f, "admin-dev").await.expect("still listed");
    assert_eq!(kept["Id"], id, "the same session");
    assert_eq!(kept["IsActive"], true);

    again.close(None).await.expect("closed");
    tokio::time::sleep(grace / 3).await;
    assert!(
        session_of(&f, "admin-dev").await.is_some(),
        "listed during the grace"
    );
    tokio::time::sleep(grace * 2).await;
    assert!(
        session_of(&f, "admin-dev").await.is_none(),
        "ended once the grace passed"
    );
}

#[foxden_test_database::test]
async fn plain_requests_to_socket_are_not_found(pool: PgPool) {
    let f = fixture(pool).await;
    let request = Request::get("/socket")
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn session_lists_follow_session_events(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect(&f, "?api_key=admin-token&deviceId=admin-dev").await;
    assert_eq!(
        next_json(&mut socket).await["MessageType"],
        "ForceKeepAlive"
    );
    socket
        .send(Message::text(
            r#"{"MessageType":"SessionsStart","Data":"0,1500"}"#,
        ))
        .await
        .expect("sent");
    // Another app on the token's device starts a session
    // (`SessionStarted`) and reports capabilities (`CapabilitiesChanged`):
    // two lists, sent at once. (The header's device id gives way to the
    // token's.)
    let capabilities = || {
        Request::post("/Sessions/Capabilities?supportsMediaControl=true")
            .header(
                header::AUTHORIZATION,
                "MediaBrowser Client=\"Phone\", Device=\"Pixel\", DeviceId=\"phone-1\", \
                 Version=\"3\", Token=\"admin-token\"",
            )
            .body(Body::empty())
            .expect("request")
    };
    let response = f
        .app
        .clone()
        .oneshot(capabilities())
        .await
        .expect("infallible");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    for _ in 0..2 {
        let list = next_json(&mut socket).await;
        assert_eq!(list["MessageType"], "Sessions");
        assert_eq!(list["MessageId"], "00000000000000000000000000000000");
        let clients: Vec<&str> = list["Data"]
            .as_array()
            .expect("sessions")
            .iter()
            .filter_map(|session| session["Client"].as_str())
            .collect();
        assert!(clients.contains(&"Phone"), "{clients:?}");
    }
    socket
        .send(Message::text(r#"{"MessageType":"SessionsStop"}"#))
        .await
        .expect("sent");
    socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    // Messages are handled in order: once the keep-alive is answered,
    // the subscription has ended.
    assert_eq!(next_json(&mut socket).await["MessageType"], "KeepAlive");
    let response = f
        .app
        .clone()
        .oneshot(capabilities())
        .await
        .expect("infallible");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let quiet = tokio::time::timeout(Duration::from_millis(300), socket.next()).await;
    assert!(quiet.is_err(), "no list after SessionsStop: {quiet:?}");
}

#[foxden_test_database::test]
async fn user_data_changes_reach_the_users_sessions(pool: PgPool) {
    let f = fixture(pool).await;
    add_movie_library(&f).await;
    let movie = only_id(&f, "Movie").await;
    let library = library_id(&f).await;
    let mut socket = connect_admin(&f).await;
    let uri = format!("/UserFavoriteItems/{movie}");
    assert_eq!(call(&f, "POST", &uri, None).await.0, StatusCode::OK);
    let changed = next_of_type(&mut socket, "UserDataChanged").await;
    assert!(is_message_id(&changed["MessageId"]), "{changed}");
    let data = &changed["Data"];
    let users = sessions(&f).await;
    assert_eq!(data["UserId"], users[0]["UserId"], "the admin");
    let list = data["UserDataList"].as_array().expect("list");
    let items: Vec<&str> = list
        .iter()
        .filter_map(|entry| entry["ItemId"].as_str())
        .collect();
    assert_eq!(
        items,
        [movie.as_str(), library.as_str()],
        "the item, then its parent"
    );
    assert_eq!(list[0]["IsFavorite"], true);
    // Progress reports are not announced.
    let progress = serde_json::json!({ "ItemId": movie, "PositionTicks": 10_000_000 });
    let reported = call(&f, "POST", "/Sessions/Playing/Progress", Some(progress)).await;
    assert_eq!(reported.0, StatusCode::NO_CONTENT);
    let quiet = tokio::time::timeout(
        Duration::from_millis(1200),
        next_of_type(&mut socket, "UserDataChanged"),
    )
    .await;
    assert!(quiet.is_err(), "no message for progress: {quiet:?}");
}

#[foxden_test_database::test]
async fn library_changes_reach_sessions(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect_admin(&f).await;
    let folder = add_movie_library(&f).await;
    let movie = only_id(&f, "Movie").await;
    let library = library_id(&f).await;
    let changed = next_of_type(&mut socket, "LibraryChanged").await;
    assert!(is_message_id(&changed["MessageId"]), "{changed}");
    let data = &changed["Data"];
    let has = |field: &str, id: &str| {
        data[field]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|value| value == id))
    };
    assert!(has("ItemsAdded", &movie), "{data}");
    assert!(has("FoldersAddedTo", &library), "{data}");
    assert!(has("CollectionFolders", &library), "{data}");
    assert_eq!(data["IsEmpty"], false);
    // Another file stays: an empty media folder skips removals.
    let other = folder.join("Ronin (1998)");
    std::fs::create_dir_all(&other).expect("folder");
    std::fs::write(other.join("Ronin (1998).mkv"), "not media").expect("file");
    std::fs::remove_dir_all(folder.join("Heat (1995)")).expect("remove movie");
    let refreshed = call(&f, "POST", "/Library/Refresh", None).await.0;
    assert_eq!(refreshed, StatusCode::NO_CONTENT);
    let changed = next_of_type(&mut socket, "LibraryChanged").await;
    let data = &changed["Data"];
    let removed = data["ItemsRemoved"].as_array().expect("removed");
    assert!(removed.iter().any(|id| id == movie.as_str()), "{data}");
}

#[foxden_test_database::test]
async fn administrators_see_library_scan_progress(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect_admin(&f).await;
    add_movie_library(&f).await;
    let library = library_id(&f).await;
    let mut seen = Vec::new();
    loop {
        let message = next_of_type(&mut socket, "RefreshProgress").await;
        assert!(is_message_id(&message["MessageId"]), "{message}");
        let data = &message["Data"];
        assert_eq!(data["ItemId"], library.as_str(), "the library: {data}");
        let percent = data["Progress"].as_str().expect("text").to_owned();
        let done = percent == "100";
        seen.push(percent);
        if done {
            break;
        }
    }
    assert_eq!(
        seen[..2],
        ["0", "0"],
        "the start, then the library as tracked"
    );
    // The scan's last share, as tracked; then its end, and the library
    // as no longer tracked.
    let mut rest = Vec::new();
    for _ in 0..3 {
        let message = next_of_type(&mut socket, "RefreshProgress").await;
        rest.push(
            message["Data"]["Progress"]
                .as_str()
                .expect("text")
                .to_owned(),
        );
    }
    assert_eq!(rest, ["100", "100", "0"]);
}

#[foxden_test_database::test]
async fn a_restart_is_announced_and_closes_the_socket(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect(&f, "?api_key=admin-token&deviceId=admin-dev").await;
    assert_eq!(
        next_json(&mut socket).await["MessageType"],
        "ForceKeepAlive"
    );
    let restarted = call(&f, "POST", "/System/Restart", None).await.0;
    assert_eq!(restarted, StatusCode::NO_CONTENT, "restart requested");
    let notice = next_json(&mut socket).await;
    assert_eq!(notice["MessageType"], "ServerRestarting", "{notice}");
    assert_eq!(notice["Data"], "", "{notice}");
    assert!(is_message_id(&notice["MessageId"]), "{notice}");
    let closed = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .expect("closed in time");
    assert!(
        matches!(closed, None | Some(Ok(Message::Close(_)) | Err(_))),
        "closed: {closed:?}"
    );
}

/// Waits for the server to close `socket`.
async fn assert_closed(socket: &mut Socket, why: &str) {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap_or_else(|_| panic!("{why} closes in time"));
        if let None | Some(Ok(Message::Close(_)) | Err(_)) = next {
            return;
        }
    }
}

#[foxden_test_database::test]
async fn revoked_tokens_close_their_sockets(pool: PgPool) {
    let f = fixture(pool).await;
    add_fred(&f).await;
    let mut user_socket = connect(&f, "?api_key=fred-token&deviceId=fred-dev").await;
    assert_eq!(
        next_json(&mut user_socket).await["MessageType"],
        "ForceKeepAlive"
    );
    let (status, _) = call(&f, "DELETE", "/Devices?id=fred-dev", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "device deleted");
    assert_closed(&mut user_socket, "the deleted device's socket").await;

    let (status, _) = call(&f, "POST", "/Auth/Keys?app=Script", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "key created");
    let (_, keys) = call(&f, "GET", "/Auth/Keys", None).await;
    let key = keys["Items"][0]["AccessToken"]
        .as_str()
        .expect("the key")
        .to_owned();
    let mut key_socket = connect(&f, &format!("?api_key={key}&deviceId=script")).await;
    assert_eq!(
        next_json(&mut key_socket).await["MessageType"],
        "ForceKeepAlive"
    );
    let (status, _) = call(&f, "DELETE", &format!("/Auth/Keys/{key}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "key revoked");
    assert_closed(&mut key_socket, "the revoked key's socket").await;
}

#[foxden_test_database::test]
async fn playback_reports_reach_session_lists(pool: PgPool) {
    let f = fixture(pool).await;
    add_movie_library(&f).await;
    let movie = only_id(&f, "Movie").await;
    let mut socket = connect_admin(&f).await;
    socket
        .send(Message::text(
            r#"{"MessageType":"SessionsStart","Data":"0,1500"}"#,
        ))
        .await
        .expect("sent");
    // Answered once the subscription is in place.
    socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    assert_eq!(next_json(&mut socket).await["MessageType"], "KeepAlive");
    let start = serde_json::json!({ "ItemId": movie });
    let started = call(&f, "POST", "/Sessions/Playing", Some(start)).await;
    assert_eq!(started.0, StatusCode::NO_CONTENT, "start reported");
    sessions_until(&mut socket, |playing: &[&str]| playing == [movie.as_str()]).await;
    let stop = serde_json::json!({ "ItemId": movie });
    let stopped = call(&f, "POST", "/Sessions/Playing/Stopped", Some(stop)).await;
    assert_eq!(stopped.0, StatusCode::NO_CONTENT, "stop reported");
    sessions_until(&mut socket, |playing: &[&str]| playing.is_empty()).await;
}

#[foxden_test_database::test]
async fn remote_control_commands_reach_the_session(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect_admin(&f).await;
    let listed = sessions(&f).await;
    let target = listed[0]["Id"].as_str().expect("session id").to_owned();
    let admin = listed[0]["UserId"].clone();
    let uri = format!("/Sessions/{target}/Playing/Pause?seekPositionTicks=5");
    assert_eq!(call(&f, "POST", &uri, None).await.0, StatusCode::NO_CONTENT);
    let playstate = next_of_type(&mut socket, "Playstate").await;
    assert!(is_message_id(&playstate["MessageId"]), "{playstate}");
    let data = &playstate["Data"];
    assert_eq!(data["Command"], "Pause", "{data}");
    assert_eq!(data["SeekPositionTicks"], 5);
    assert_eq!(data["ControllingUserId"], admin, "the caller's user");
    let uri = format!("/Sessions/{target}/Command/GoHome");
    assert_eq!(call(&f, "POST", &uri, None).await.0, StatusCode::NO_CONTENT);
    let command = next_of_type(&mut socket, "GeneralCommand").await;
    assert_eq!(command["Data"]["Name"], "GoHome", "{command}");
    assert_eq!(command["Data"]["Arguments"], serde_json::json!({}));
    assert_eq!(command["Data"]["ControllingUserId"], admin);
    let volume = serde_json::json!({"Name": "SetVolume", "Arguments": {"Volume": "50"}});
    let uri = format!("/Sessions/{target}/Command");
    assert_eq!(
        call(&f, "POST", &uri, Some(volume)).await.0,
        StatusCode::NO_CONTENT
    );
    let command = next_of_type(&mut socket, "GeneralCommand").await;
    assert_eq!(command["Data"]["Arguments"]["Volume"], "50", "{command}");
    let message = serde_json::json!({"Text": "Dinner", "TimeoutMs": 5000});
    let uri = format!("/Sessions/{target}/Message");
    assert_eq!(
        call(&f, "POST", &uri, Some(message)).await.0,
        StatusCode::NO_CONTENT
    );
    let shown = next_of_type(&mut socket, "GeneralCommand").await;
    let data = &shown["Data"];
    assert_eq!(data["Name"], "DisplayMessage", "{shown}");
    assert_eq!(
        data["Arguments"],
        serde_json::json!({"Header": "Message from Server", "Text": "Dinner", "TimeoutMs": "5000"})
    );
    assert_eq!(
        data["ControllingUserId"],
        "00000000000000000000000000000000"
    );
    let uri = format!("/Sessions/{target}/Viewing?itemType=movie&itemId=abc&itemName=Heat");
    assert_eq!(call(&f, "POST", &uri, None).await.0, StatusCode::NO_CONTENT);
    let browse = next_of_type(&mut socket, "GeneralCommand").await;
    let data = &browse["Data"];
    assert_eq!(data["Name"], "DisplayContent", "{browse}");
    assert_eq!(
        data["Arguments"],
        serde_json::json!({"ItemId": "abc", "ItemName": "Heat", "ItemType": "Movie"}),
        "the kind's own spelling"
    );
    assert_eq!(data["ControllingUserId"], admin);
    for (uri, body, expected) in [
        (
            format!("/Sessions/{target}/Viewing?itemType=Nope&itemId=a&itemName=b"),
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/Sessions/{target}/Viewing?itemType=Movie&itemId=a"),
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/Sessions/gone/Command/GoHome".to_owned(),
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/Sessions/{target}/Command/Nope"),
            None,
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/Sessions/{target}/Message"),
            Some(serde_json::json!({"Header": "x"})),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(call(&f, "POST", &uri, body).await.0, expected, "{uri}");
    }
}

#[foxden_test_database::test]
async fn task_runs_reach_task_lists_and_administrators(pool: PgPool) {
    let f = fixture(pool).await;
    add_fred(&f).await;
    let mut user_socket = connect(&f, "?api_key=fred-token&deviceId=fred-dev").await;
    let mut socket = connect_admin(&f).await;
    let start = r#"{"MessageType":"ScheduledTasksInfoStart","Data":"0,1000"}"#;
    for subscriber in [&mut user_socket, &mut socket] {
        subscriber.send(Message::text(start)).await.expect("sent");
    }
    socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    assert_eq!(next_json(&mut socket).await["MessageType"], "KeepAlive");
    let scan = "7738148ffcd07979c7ceb148e06b3aed";
    let started = call(&f, "POST", &format!("/ScheduledTasks/Running/{scan}"), None).await;
    assert_eq!(started.0, StatusCode::NO_CONTENT, "run");
    let list = next_of_type(&mut socket, "ScheduledTasksInfo").await;
    assert_eq!(list["MessageId"], "00000000000000000000000000000000");
    let task = list["Data"]
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Id"] == scan)
        .expect("the scan task")
        .clone();
    assert_eq!(task["State"], "Running", "{task}");
    let ended = next_of_type(&mut socket, "ScheduledTaskEnded").await;
    assert!(is_message_id(&ended["MessageId"]), "{ended}");
    assert_eq!(ended["Data"]["Id"], scan, "{ended}");
    assert_eq!(ended["Data"]["Status"], "Completed");
    socket
        .send(Message::text(r#"{"MessageType":"ScheduledTasksInfoStop"}"#))
        .await
        .expect("sent");
    // A user's subscription is ignored: up to the answer to a later
    // keep-alive, the user's socket got no task list.
    user_socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    loop {
        let message = next_json(&mut user_socket).await;
        assert_ne!(message["MessageType"], "ScheduledTasksInfo", "{message}");
        if message["MessageType"] == "KeepAlive" {
            break;
        }
    }
}

#[foxden_test_database::test]
async fn new_activity_entries_reach_subscribers_and_the_log(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect_admin(&f).await;
    socket
        .send(Message::text(
            r#"{"MessageType":"ActivityLogEntryStart","Data":"0,1000"}"#,
        ))
        .await
        .expect("sent");
    socket
        .send(Message::text(r#"{"MessageType":"KeepAlive"}"#))
        .await
        .expect("sent");
    assert_eq!(next_json(&mut socket).await["MessageType"], "KeepAlive");
    for (name, severity) in [("Older", "Information"), ("Scan failed", "Error")] {
        let entry = foxden_db::NewActivity {
            name: name.to_owned(),
            overview: Some("Details".to_owned()),
            short_overview: None,
            kind: "TaskFailed".to_owned(),
            user_id: Uuid::nil(),
            item_id: None,
            severity: severity.to_owned(),
        };
        foxden_api::add_activity(&f.state, entry).await;
    }
    let cue = next_of_type(&mut socket, "ActivityLogEntry").await;
    assert_eq!(cue["Data"], serde_json::json!([]), "a cue to read the log");
    assert_eq!(cue["MessageId"], "00000000000000000000000000000000");
    // The socket's session start is logged too, with its user.
    let uri = "/System/ActivityLog/Entries?limit=1&hasUserId=false";
    let (status, page) = call(&f, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["TotalRecordCount"], 2, "{page}");
    assert_eq!(page["StartIndex"], 0);
    let entry = &page["Items"][0];
    assert_eq!(entry["Name"], "Scan failed", "newest first: {page}");
    assert_eq!(entry["Severity"], "Error");
    assert_eq!(entry["Type"], "TaskFailed");
    assert_eq!(entry["UserId"], "00000000000000000000000000000000");
    assert!(entry["Date"].is_string(), "{entry}");
    let (_, with_user) = call(
        &f,
        "GET",
        "/System/ActivityLog/Entries?hasUserId=true",
        None,
    )
    .await;
    assert_eq!(with_user["TotalRecordCount"], 1, "the session start");
    assert_eq!(with_user["Items"][0]["Type"], "SessionStarted");
    let uri = "/System/ActivityLog/Entries?minDate=2999-01-01T00:00:00Z";
    let (_, later) = call(&f, "GET", uri, None).await;
    assert_eq!(later["Items"], serde_json::json!([]));
    let (_, second) = call(
        &f,
        "GET",
        "/System/ActivityLog/Entries?startIndex=1&hasUserId=false",
        None,
    )
    .await;
    assert_eq!(second["Items"][0]["Name"], "Older");
    assert_eq!(second["StartIndex"], 1);
}

/// The event feed (`/foxden/Events`) with `query`, for the administrator.
async fn follow_events(f: &Fixture, query: &str) -> Socket {
    let url = format!(
        "ws://{}/foxden/Events?api_key=admin-token{query}",
        f.address
    );
    tokio_tungstenite::connect_async(url)
        .await
        .expect("connects")
        .0
}

/// A user who is not an administrator, `fred`, with the token
/// `fred-token` on the device `fred-dev`.
async fn add_fred(f: &Fixture) {
    let (status, user) = call(f, "POST", "/Users/New", Some(json!({"Name": "fred"}))).await;
    assert_eq!(status, StatusCode::OK, "{user}");
    let fred = user["Id"].as_str().expect("id").replace('-', "");
    f.state
        .database
        .devices()
        .create(&NewDevice {
            user_id: Uuid::parse_str(&fred).expect("a GUID"),
            access_token: "fred-token",
            app_name: "Test",
            app_version: "1",
            device_name: "Phone",
            device_id: "fred-dev",
        })
        .await
        .expect("device");
}

/// The feed's refusal status for `query`.
async fn feed_refusal(f: &Fixture, query: &str) -> StatusCode {
    let url = format!("ws://{}/foxden/Events{query}", f.address);
    match tokio_tungstenite::connect_async(url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => response.status(),
        other => panic!("refused, got {other:?}"),
    }
}

#[foxden_test_database::test]
async fn the_event_feed_is_for_administrators(pool: PgPool) {
    let f = fixture(pool).await;
    assert_eq!(feed_refusal(&f, "").await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        feed_refusal(&f, "?api_key=admin-token&Types=NoSuchEvent").await,
        StatusCode::BAD_REQUEST
    );
    add_fred(&f).await;
    assert_eq!(
        feed_refusal(&f, "?api_key=fred-token").await,
        StatusCode::FORBIDDEN,
        "not an administrator"
    );
}

#[foxden_test_database::test]
async fn the_event_feed_streams_filters_and_resumes(pool: PgPool) {
    let f = fixture(pool).await;
    let mut feed = follow_events(&f, "&Types=ItemAdded,usercreated").await;
    let hello = next_json(&mut feed).await;
    assert_eq!(hello["Type"], "Hello", "{hello}");
    assert_eq!(hello["Data"]["Missed"], false);
    let instance = hello["Data"]["Instance"]
        .as_str()
        .expect("an id")
        .to_owned();
    let (status, _) = call(&f, "POST", "/Users/New", Some(json!({"Name": "fred"}))).await;
    assert_eq!(status, StatusCode::OK);
    let created = next_json(&mut feed).await;
    assert_eq!(created["Type"], "UserCreated", "{created}");
    assert_eq!(created["Data"]["UserName"], "fred");
    add_movie_library(&f).await;
    loop {
        let event = next_json(&mut feed).await;
        assert_eq!(
            event["Type"], "ItemAdded",
            "only the types asked for: {event}"
        );
        if event["Data"]["Type"] == "Movie" {
            assert_eq!(event["Data"]["Name"], "Heat", "{event}");
            break;
        }
    }

    let first = created["Sequence"].as_u64().expect("a number");
    let query = format!("&Types=UserCreated&Instance={instance}&After={}", first - 1);
    let mut resumed = follow_events(&f, &query).await;
    let hello = next_json(&mut resumed).await;
    assert_eq!(hello["Data"]["Missed"], false, "{hello}");
    let again = next_json(&mut resumed).await;
    assert_eq!(again, created, "the kept event, as sent before");

    let other_run = format!("&Instance={}&After=1", Uuid::new_v4());
    let mut restarted = follow_events(&f, &other_run).await;
    let hello = next_json(&mut restarted).await;
    assert_eq!(
        hello["Data"]["Missed"], true,
        "numbers of another run: {hello}"
    );
}

#[foxden_test_database::test]
async fn a_plugin_follows_with_its_api_key(pool: PgPool) {
    let f = fixture(pool).await;
    let (status, _) = call(&f, "POST", "/Auth/Keys?app=Notifier", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, keys) = call(&f, "GET", "/Auth/Keys", None).await;
    assert_eq!(status, StatusCode::OK, "{keys}");
    let key = keys["Items"][0]["AccessToken"].as_str().expect("a key");
    let url = format!("ws://{}/foxden/Events?api_key={key}&After=1000", f.address);
    let mut feed = tokio_tungstenite::connect_async(url)
        .await
        .expect("an API key may follow")
        .0;
    let hello = next_json(&mut feed).await;
    assert_eq!(hello["Type"], "Hello", "{hello}");
    assert_eq!(
        hello["Data"]["Missed"], true,
        "a number not reached yet belongs to an earlier run"
    );
    let instance = hello["Data"]["Instance"].as_str().expect("an id");
    assert!(
        is_message_id(&hello["Data"]["Instance"]),
        "N form: {instance}"
    );
    feed.send(Message::Text("anything".into()))
        .await
        .expect("sent");
    let (status, _) = call(&f, "POST", "/Users/New", Some(json!({"Name": "fred"}))).await;
    assert_eq!(status, StatusCode::OK);
    let created = next_json(&mut feed).await;
    assert_eq!(
        created["Type"], "UserCreated",
        "what plugins send is ignored: {created}"
    );
}

/// A form posted to the web client as the administrator's browser
/// (its token and device in the cookies); the redirect's target.
async fn post_form(f: &Fixture, uri: &str, form: &str) -> String {
    let request = Request::post(uri)
        .header(
            header::COOKIE,
            "foxden_token=admin-token; foxden_device=admin-dev",
        )
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(form.to_owned()))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "{uri}");
    response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// P23.7b1: the dashboard's stop and message buttons reach the session's
/// socket.
#[foxden_test_database::test]
async fn the_dashboard_controls_a_session(pool: PgPool) {
    let f = fixture(pool).await;
    let mut socket = connect_admin(&f).await;
    let capabilities = json!({"PlayableMediaTypes": ["Video"], "SupportsMediaControl": true});
    let (status, _) = call(
        &f,
        "POST",
        "/Sessions/Capabilities/Full",
        Some(capabilities),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let id = sessions(&f).await[0]["Id"]
        .as_str()
        .expect("the session")
        .to_owned();
    let base = format!("/web/dashboard/sessions/{id}");

    let back = post_form(&f, &format!("{base}/message"), "text=Dinner+is+ready").await;
    assert_eq!(back, "/web/dashboard");
    let message = next_of_type(&mut socket, "GeneralCommand").await;
    assert_eq!(message["Data"]["Name"], "DisplayMessage", "{message}");
    assert_eq!(message["Data"]["Arguments"]["Text"], "Dinner is ready");
    assert_eq!(message["Data"]["Arguments"]["TimeoutMs"], "5000");

    post_form(&f, &format!("{base}/playstate"), "command=Stop").await;
    let stop = next_of_type(&mut socket, "Playstate").await;
    assert_eq!(stop["Data"]["Command"], "Stop", "{stop}");
}
