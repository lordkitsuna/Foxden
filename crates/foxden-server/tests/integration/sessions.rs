//! The Session routes through the full HTTP shell.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    pool: PgPool,
    kim: Uuid,
    _dirs: TempDir,
}

async fn add_user(pool: &PgPool, name: &str, admin: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            is_administrator)
         VALUES ($1, $2, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', $3)",
    )
    .bind(id)
    .bind(name)
    .bind(admin)
    .execute(pool)
    .await
    .expect("user");
    id
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let admin = add_user(&pool, "admin", true).await;
    add_user(&pool, "erin", false).await;
    let kim = add_user(&pool, "kim", false).await;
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
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: foxden_server::app(state, &dirs.path().join("web")),
        pool,
        kim,
        _dirs: dirs,
    }
}

async fn send(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Client=\"Web\", Device=\"Firefox\", DeviceId=\"other\", Version=\"2\", Token=\"{token}\""),
    );
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    fixture
        .app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("infallible")
}

async fn json(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK, "expected a JSON result");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("JSON")
}

/// Logs `name` in from `device_id`; returns (token, session).
async fn login(fixture: &Fixture, name: &str, device_id: &str) -> (String, Value) {
    let request = Request::post("/Users/AuthenticateByName")
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Client=\"Web\", Device=\"Firefox\", DeviceId=\"{device_id}\", Version=\"2\""),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"Username": name, "Pw": ""}).to_string()))
        .expect("request");
    let response = fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");
    let result = json(response).await;
    let token = result["AccessToken"].as_str().expect("token").to_owned();
    (token, result["SessionInfo"].clone())
}

fn ids(sessions: &Value) -> Vec<String> {
    sessions
        .as_array()
        .expect("array")
        .iter()
        .map(|session| session["Id"].as_str().expect("id").to_owned())
        .collect()
}

#[foxden_test_database::test]
async fn listing_sessions(pool: PgPool) {
    let fixture = fixture(pool).await;
    let (erin, erin_session) = login(&fixture, "erin", "dev-1").await;
    let (kim, kim_session) = login(&fixture, "kim", "dev-2").await;
    let erin_id = erin_session["Id"].as_str().expect("id").to_owned();
    let kim_id = kim_session["Id"].as_str().expect("id").to_owned();

    let mut all = ids(&json(send(&fixture, "GET", "/Sessions", "admin-token", None).await).await);
    all.sort();
    let mut expected = vec![erin_id.clone(), kim_id.clone()];
    expected.sort();
    assert_eq!(all, expected, "administrators see every session");
    assert_eq!(
        ids(&json(send(&fixture, "GET", "/Sessions", &erin, None).await).await),
        std::slice::from_ref(&erin_id)
    );
    assert_eq!(
        ids(&json(
            send(
                &fixture,
                "GET",
                "/Sessions?deviceId=DEV-2",
                "admin-token",
                None
            )
            .await
        )
        .await),
        std::slice::from_ref(&kim_id)
    );
    let other = format!("/Sessions?controllableByUserId={}", fixture.kim);
    assert_eq!(
        send(&fixture, "GET", &other, &erin, None).await.status(),
        StatusCode::FORBIDDEN
    );
    let controllable = json(send(&fixture, "GET", &other, &kim, None).await).await;
    assert_eq!(
        controllable,
        json!([]),
        "no session supports remote control yet"
    );

    // Only administrators add users to a session (stricter than
    // Jellyfin); an additional user sees the session too.
    let add = format!("/Sessions/{erin_id}/User/{}", fixture.kim);
    assert_eq!(
        send(&fixture, "POST", &add, &erin, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&fixture, "POST", &add, "admin-token", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let kim_view = ids(&json(send(&fixture, "GET", "/Sessions", &kim, None).await).await);
    assert!(
        kim_view.contains(&erin_id),
        "kim was added to {erin_id}: {kim_view:?}"
    );
    let erin_view = json(send(&fixture, "GET", "/Sessions", &erin, None).await).await;
    assert_eq!(erin_view[0]["AdditionalUsers"][0]["UserName"], "kim");
    // The session's user or the added user may take the added user out;
    // someone else may not.
    let erin_user = erin_session["UserId"].as_str().expect("user id");
    let take_erin = format!("/Sessions/{erin_id}/User/{erin_user}");
    assert_eq!(
        send(&fixture, "DELETE", &take_erin, &kim, None)
            .await
            .status(),
        StatusCode::FORBIDDEN,
        "erin's session, and erin is the one named"
    );
    assert_eq!(
        send(&fixture, "DELETE", &add, &kim, None).await.status(),
        StatusCode::NO_CONTENT,
        "kim leaves"
    );
    assert!(
        !ids(&json(send(&fixture, "GET", "/Sessions", &kim, None).await).await).contains(&erin_id)
    );
    send(&fixture, "POST", &add, "admin-token", None).await;
    assert_eq!(
        send(&fixture, "DELETE", &add, &erin, None).await.status(),
        StatusCode::NO_CONTENT,
        "erin takes kim out"
    );

    let primary = format!("/Sessions/{erin_id}/User/{erin_user}");
    assert_eq!(
        send(&fixture, "POST", &primary, "admin-token", None)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let missing = format!("/Sessions/nope/User/{}", fixture.kim);
    assert_eq!(
        send(&fixture, "POST", &missing, "admin-token", None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let nobody = format!("/Sessions/{erin_id}/User/{}", Uuid::new_v4());
    assert_eq!(
        send(&fixture, "POST", &nobody, "admin-token", None)
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "an unknown user is a 404 (Jellyfin: 500; M1 review, J)"
    );

    // Remote control and "now viewing" only of the caller's own sessions
    // (stricter than Jellyfin), administrators any.
    let message = json!({"Text": "Hello"});
    for (session, token, expected) in [
        (&kim_id, erin.as_str(), StatusCode::FORBIDDEN),
        (&erin_id, erin.as_str(), StatusCode::NO_CONTENT),
        (&kim_id, "admin-token", StatusCode::NO_CONTENT),
    ] {
        let uri = format!("/Sessions/{session}/Message");
        let answer = send(&fixture, "POST", &uri, token, Some(message.clone())).await;
        assert_eq!(answer.status(), expected, "{uri} by {token}");
    }
    let viewing = format!(
        "/Sessions/Viewing?sessionId={kim_id}&itemId={}",
        Uuid::new_v4()
    );
    assert_eq!(
        send(&fixture, "POST", &viewing, &erin, None).await.status(),
        StatusCode::FORBIDDEN
    );
}

#[foxden_test_database::test]
async fn capabilities_and_logout(pool: PgPool) {
    let fixture = fixture(pool).await;
    let (erin, session) = login(&fixture, "erin", "dev-1").await;
    // Without `id`, the caller's session comes from its authorization: the
    // header's device id ("other") gives way to the token's (stricter than
    // Jellyfin), so this reaches erin's own session.
    let query =
        "/Sessions/Capabilities?playableMediaTypes=Audio,Bogus,Video&supportedCommands=MoveUp";
    assert_eq!(
        send(&fixture, "POST", query, &erin, None).await.status(),
        StatusCode::NO_CONTENT
    );
    let listed = json(send(&fixture, "GET", "/Sessions", "admin-token", None).await).await;
    let found = listed
        .as_array()
        .expect("array")
        .iter()
        .find(|listed| listed["DeviceId"] == "dev-1")
        .cloned()
        .expect("the token's device id wins over the header's");
    assert!(
        !listed
            .as_array()
            .expect("array")
            .iter()
            .any(|listed| listed["DeviceId"] == "other"),
        "no session for the header's device"
    );
    assert_eq!(
        found["Capabilities"]["PlayableMediaTypes"],
        json!(["Audio", "Video"])
    );
    assert_eq!(found["PlayableMediaTypes"], json!(["Audio", "Video"]));
    assert_eq!(
        found["Capabilities"]["SupportedCommands"],
        json!(["MoveUp"])
    );
    assert_eq!(found["Capabilities"]["SupportsPersistentIdentifier"], true);

    let id = session["Id"].as_str().expect("id");
    let full = format!("/Sessions/Capabilities/Full?id={id}");
    let body = json!({"PlayableMediaTypes": "Video", "SupportsMediaControl": true});
    assert_eq!(
        send(&fixture, "POST", &full, &erin, Some(body))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let listed = json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=dev-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(
        listed[0]["Capabilities"]["PlayableMediaTypes"],
        json!(["Video"])
    );
    assert_eq!(
        listed[0]["Capabilities"]["SupportsPersistentIdentifier"], false,
        "the body's default"
    );
    assert_eq!(
        listed[0]["SupportsRemoteControl"], false,
        "no WebSocket controller"
    );
    let other = send(
        &fixture,
        "POST",
        "/Sessions/Capabilities?id=nope",
        &erin,
        None,
    )
    .await;
    assert_eq!(
        other.status(),
        StatusCode::FORBIDDEN,
        "another session's capabilities need an administrator (stricter than Jellyfin)"
    );
    let unknown = send(
        &fixture,
        "POST",
        "/Sessions/Capabilities?id=nope",
        "admin-token",
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    assert_eq!(
        send(&fixture, "POST", "/Sessions/Logout", &erin, None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&fixture, "GET", "/Sessions", &erin, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let left = json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=dev-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(left, json!([]), "the device's sessions ended");
}

#[foxden_test_database::test]
async fn custom_device_names_and_providers(pool: PgPool) {
    let fixture = fixture(pool).await;
    sqlx::query("INSERT INTO device_options (device_id, custom_name) VALUES ('tv', 'Living Room')")
        .execute(&fixture.pool)
        .await
        .expect("options");
    let (erin, session) = login(&fixture, "erin", "tv").await;
    assert_eq!(session["DeviceName"], "Living Room");
    assert_eq!(session["HasCustomDeviceName"], true);

    assert_eq!(
        send(&fixture, "GET", "/Auth/Providers", &erin, None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let providers = json(send(&fixture, "GET", "/Auth/Providers", "admin-token", None).await).await;
    assert_eq!(
        providers,
        json!([{"Id": "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider", "Name": "Default"}])
    );
    let reset = json(
        send(
            &fixture,
            "GET",
            "/Auth/PasswordResetProviders",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(reset[0]["Name"], "Default Password Reset Provider");
}

#[foxden_test_database::test]
async fn another_user_on_the_same_device_id_gets_a_session_of_its_own(pool: PgPool) {
    let fixture = fixture(pool).await;
    let (erin, erin_session) = login(&fixture, "erin", "shared-dev").await;
    let (kim, kim_session) = login(&fixture, "kim", "shared-dev").await;
    let erin_id = erin_session["Id"].as_str().expect("id").to_owned();
    let kim_id = kim_session["Id"].as_str().expect("id").to_owned();
    assert_ne!(erin_id, kim_id, "one session per user");
    let listed = json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=shared-dev",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    let erin_listed = listed
        .as_array()
        .expect("array")
        .iter()
        .find(|session| session["Id"] == erin_id.as_str())
        .cloned()
        .expect("erin's session outlives kim's sign-in");
    assert_eq!(
        erin_listed["UserId"], erin_session["UserId"],
        "still erin's"
    );
    assert_eq!(
        send(&fixture, "GET", "/Sessions", &erin, None)
            .await
            .status(),
        StatusCode::OK,
        "kim's sign-in left erin's token alone"
    );
    let uri = format!("/Sessions/{erin_id}/Message");
    let answer = send(&fixture, "POST", &uri, &kim, Some(json!({"Text": "Hi"}))).await;
    assert_eq!(answer.status(), StatusCode::FORBIDDEN, "erin's session");

    assert_eq!(
        send(&fixture, "POST", "/Sessions/Logout", &kim, None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let left = ids(&json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=shared-dev",
            "admin-token",
            None,
        )
        .await,
    )
    .await);
    assert_eq!(left, [erin_id], "kim's logout ends only kim's session");
}
