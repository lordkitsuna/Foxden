//! `POST /Users/AuthenticateByName` through the full HTTP shell, then the
//! issued token on an `[Authorize]` endpoint.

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
use foxden_auth::PasswordHash;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";
const CLIENT: &str =
    r#"MediaBrowser Client="Jellyfin Web", Device="Firefox", DeviceId="dev-1", Version="10.11.11""#;

struct Fixture {
    app: Router,
    pool: PgPool,
    user: Uuid,
    _dirs: TempDir,
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, authentication_provider_id,
                            password_reset_provider_id)
         VALUES ($1, 'Erin', $2, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default')",
    )
    .bind(user)
    .bind(PasswordHash::create("secret").to_string())
    .execute(&pool)
    .await
    .expect("user");
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: foxden_server::app(state, &dirs.path().join("web")),
        pool,
        user,
        _dirs: dirs,
    }
}

async fn send(fixture: &Fixture, request: Request<Body>) -> Response {
    fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
}

fn login(authorization: &str, json: &str) -> Request<Body> {
    Request::post("/Users/AuthenticateByName")
        .header(header::AUTHORIZATION, authorization)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json.to_owned()))
        .expect("request")
}

fn endpoint(token: &str) -> Request<Body> {
    Request::get("/System/Endpoint")
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .body(Body::empty())
        .expect("request")
}

async fn json(response: Response) -> Value {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("JSON")
}

#[foxden_test_database::test]
async fn login_then_use_the_token(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let result = json(response).await;
    let token = result["AccessToken"].as_str().expect("token").to_owned();
    assert_eq!(token.len(), 32);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(result["ServerId"], SERVER_ID);
    assert_eq!(result["User"]["Name"], "Erin");
    assert_eq!(result["User"]["HasPassword"], true);
    assert!(result["User"]["LastLoginDate"].is_string());

    let session = &result["SessionInfo"];
    // A user's session is keyed by client, device and user.
    let key = format!("Jellyfin Webdev-1{}", fixture.user.simple());
    let expected_id = foxden_core::md5_guid(&key).simple().to_string();
    assert_eq!(session["Id"], expected_id.as_str());
    assert_eq!(
        session["UserId"],
        fixture.user.simple().to_string().as_str()
    );
    assert_eq!(session["UserName"], "Erin");
    assert_eq!(session["Client"], "Jellyfin Web");
    assert_eq!(session["DeviceName"], "Firefox");
    assert_eq!(session["DeviceId"], "dev-1");
    assert_eq!(session["ApplicationVersion"], "10.11.11");
    assert_eq!(session["RemoteEndPoint"], "127.0.0.1");
    assert_eq!(session["IsActive"], true);
    assert_eq!(session["SupportsRemoteControl"], false);
    assert_eq!(session["HasCustomDeviceName"], false);
    assert_eq!(
        session["LastPlaybackCheckIn"],
        "0001-01-01T00:00:00.0000000Z"
    );
    assert_eq!(session["PlayState"]["RepeatMode"], "RepeatNone");
    assert_eq!(session["PlayState"]["PlaybackOrder"], "Default");
    assert_eq!(
        session["Capabilities"]["SupportsPersistentIdentifier"],
        true
    );
    assert_eq!(session["NowPlayingQueue"], Value::Array(Vec::new()));
    assert!(session.get("DeviceType").is_none(), "null is not written");

    assert_eq!(
        send(&fixture, endpoint(&token)).await.status(),
        StatusCode::OK
    );

    // A second login on the same device replaces the first token.
    let again = json(
        send(
            &fixture,
            login(CLIENT, r#"{"Username":"Erin","Pw":"secret"}"#),
        )
        .await,
    )
    .await;
    assert_eq!(again["SessionInfo"]["Id"], expected_id.as_str());
    assert_eq!(
        send(&fixture, endpoint(&token)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let new_token = again["AccessToken"].as_str().expect("token");
    assert_eq!(
        send(&fixture, endpoint(new_token)).await.status(),
        StatusCode::OK
    );
    let devices: i64 = sqlx::query_scalar("SELECT count(*) FROM devices")
        .fetch_one(&fixture.pool)
        .await
        .expect("count");
    assert_eq!(devices, 1);
}

#[foxden_test_database::test]
async fn failures_map_to_jellyfin_statuses(pool: PgPool) {
    let fixture = fixture(pool).await;
    let wrong = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"nope"}"#),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.headers()[header::CONTENT_TYPE], "text/plain");
    let unknown = send(&fixture, login(CLIENT, r#"{"Username":"x","Pw":""}"#)).await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    let blank = send(&fixture, login(CLIENT, r#"{"Username":" ","Pw":""}"#)).await;
    assert_eq!(blank.status(), StatusCode::BAD_REQUEST);
    let no_device = send(
        &fixture,
        login(
            r#"MediaBrowser Client="Web", Device="F", Version="1""#,
            r#"{"Username":"erin","Pw":"secret"}"#,
        ),
    )
    .await;
    assert_eq!(no_device.status(), StatusCode::BAD_REQUEST);
    let no_body = Request::post("/Users/AuthenticateByName")
        .header(header::AUTHORIZATION, CLIENT)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .expect("request");
    let response = send(&fixture, no_body).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/problem+json; charset=utf-8"
    );

    sqlx::query("UPDATE users SET enable_all_devices = false")
        .execute(&fixture.pool)
        .await
        .expect("devices");
    let device = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(device.status(), StatusCode::FORBIDDEN, "device not enabled");
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'EnabledDevices', '{DEV-1}')",
    )
    .bind(fixture.user)
    .execute(&fixture.pool)
    .await
    .expect("preference");
    sqlx::query("UPDATE users SET max_active_sessions = 1")
        .execute(&fixture.pool)
        .await
        .expect("limit");
    let first = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK, "device ids ignore case");
    let second = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(
        second.status(),
        StatusCode::FORBIDDEN,
        "at the session limit"
    );
}

/// M1 review, C: three free failures per address, then a wait that refuses
/// even the right password with 429 and `Retry-After`; failures are
/// forgotten only with time.
#[foxden_test_database::test]
async fn repeated_failures_are_throttled(pool: PgPool) {
    let fixture = fixture(pool).await;
    for _ in 0..3 {
        let wrong = send(
            &fixture,
            login(CLIENT, r#"{"Username":"erin","Pw":"nope"}"#),
        )
        .await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    let throttled = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(throttled.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(throttled.headers()[header::RETRY_AFTER], "1");
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let allowed = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(allowed.status(), StatusCode::OK, "after the wait");
    // A success does not clear the address: logging in to one account
    // must not reset guessing at another. The next try waits a second
    // from the success's start, which a slow login (a loaded test
    // machine) may already have spent; then the one after it waits two.
    // A cleared address would let both through.
    let mut statuses = Vec::new();
    for _ in 0..2 {
        let wrong = send(
            &fixture,
            login(CLIENT, r#"{"Username":"erin","Pw":"nope"}"#),
        )
        .await;
        statuses.push(wrong.status());
        if wrong.status() == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
    }
    assert_eq!(
        statuses.last(),
        Some(&StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
}

/// Audit, 2026-12-23: a name longer than any user's is a wrong name (401,
/// counted against the address), and the failure's log entry keeps only
/// as much of it as a name can be.
#[foxden_test_database::test]
async fn an_overlong_name_is_a_counted_failure(pool: PgPool) {
    let fixture = fixture(pool).await;
    // 40 000 bytes: far past any name, within the sign-in body limit
    // (64 KiB; a longer body is a 413 before the throttle).
    let name = "erin".repeat(10_000);
    let body = serde_json::json!({"Username": name, "Pw": "secret"}).to_string();
    for _ in 0..3 {
        let refused = send(&fixture, login(CLIENT, &body)).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    let throttled = send(
        &fixture,
        login(CLIENT, r#"{"Username":"erin","Pw":"secret"}"#),
    )
    .await;
    assert_eq!(
        throttled.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the failures counted for the address"
    );
    let longest: Option<i32> = sqlx::query_scalar(
        "SELECT max(octet_length(name)) FROM activity_log WHERE type = 'AuthenticationFailed'",
    )
    .fetch_one(&fixture.pool)
    .await
    .expect("activity log");
    let longest = longest.expect("failures are logged");
    let bound = i32::try_from(foxden_core::MAX_USERNAME_BYTES).expect("small");
    assert!(longest < 2 * bound, "{longest} bytes");
}
