//! QuickConnect through the full HTTP shell: a TV asks, a signed-in user
//! authorizes the code, the TV logs in with its secret.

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

const TV: &str =
    r#"MediaBrowser Client="TV App", Device="Television", DeviceId="tv-1", Version="3""#;

struct Fixture {
    app: Router,
    config: Arc<ConfigStore>,
    admin: Uuid,
    _dirs: TempDir,
}

async fn add_user(pool: &PgPool, database: &Database, name: &str, admin: bool) -> Uuid {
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
    let token = format!("{name}-token");
    let device_id = format!("{name}-dev");
    database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: &token,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: &device_id,
        })
        .await
        .expect("device");
    id
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let admin = add_user(&pool, &database, "admin", true).await;
    add_user(&pool, &database, "erin", false).await;
    let state = AppState::new(
        Arc::clone(&config),
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: foxden_server::app(state, &dirs.path().join("web")),
        config,
        admin,
        _dirs: dirs,
    }
}

async fn send(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    authorization: &str,
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, authorization);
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

fn token(name: &str) -> String {
    format!("MediaBrowser Token=\"{name}-token\"")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

async fn json(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK, "expected a JSON result");
    serde_json::from_str(&text(response).await).expect("JSON")
}

#[foxden_test_database::test]
async fn a_device_logs_in_with_an_authorized_code(pool: PgPool) {
    let fixture = fixture(pool).await;
    assert_eq!(
        json(send(&fixture, "GET", "/QuickConnect/Enabled", "", None).await).await,
        true
    );
    let anonymous = send(
        &fixture,
        "POST",
        "/QuickConnect/Initiate",
        "MediaBrowser Client=\"TV\"",
        None,
    )
    .await;
    assert_eq!(
        anonymous.status(),
        StatusCode::BAD_REQUEST,
        "client fields are required"
    );

    let request = json(send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await).await;
    let code = request["Code"].as_str().expect("code").to_owned();
    let secret = request["Secret"].as_str().expect("secret").to_owned();
    assert_eq!(code.len(), 6);
    assert_eq!(secret.len(), 64);
    assert_eq!(request["Authenticated"], false);
    assert_eq!(request["DeviceId"], "tv-1");
    assert_eq!(request["AppName"], "TV App");

    let unknown = send(
        &fixture,
        "GET",
        "/QuickConnect/Connect?secret=nope",
        "",
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(unknown).await, "\"Unknown secret\"");
    let early = send(
        &fixture,
        "POST",
        "/Users/AuthenticateWithQuickConnect",
        "",
        Some(json!({"Secret": secret})),
    )
    .await;
    assert_eq!(early.status(), StatusCode::NOT_FOUND, "not authorized yet");

    let other_user = format!(
        "/QuickConnect/Authorize?code={code}&userId={}",
        fixture.admin
    );
    assert_eq!(
        send(&fixture, "POST", &other_user, &token("erin"), None)
            .await
            .status(),
        StatusCode::FORBIDDEN,
        "only administrators authorize for others"
    );
    let authorize = format!("/QuickConnect/Authorize?code={code}");
    assert_eq!(
        json(send(&fixture, "POST", &authorize, &token("erin"), None).await).await,
        true
    );
    let again = send(&fixture, "POST", &authorize, &token("erin"), None).await;
    assert_eq!(again.status(), StatusCode::CONFLICT, "already authorized");

    let status = json(
        send(
            &fixture,
            "GET",
            &format!("/QuickConnect/Connect?secret={secret}"),
            "",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(status["Authenticated"], true);
    let login = json(
        send(
            &fixture,
            "POST",
            "/Users/AuthenticateWithQuickConnect",
            "",
            Some(json!({"Secret": secret})),
        )
        .await,
    )
    .await;
    assert_eq!(login["User"]["Name"], "erin");
    assert_eq!(login["SessionInfo"]["DeviceId"], "tv-1");
    assert_eq!(login["SessionInfo"]["DeviceName"], "Television");
    assert!(
        login["SessionInfo"].get("RemoteEndPoint").is_none(),
        "QuickConnect passes no address"
    );
    let tv_token = login["AccessToken"].as_str().expect("token").to_owned();
    let me = json(
        send(
            &fixture,
            "GET",
            "/Users/Me",
            &format!("MediaBrowser Token=\"{tv_token}\""),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(me["Name"], "erin");
    let repeated = json(
        send(
            &fixture,
            "POST",
            "/Users/AuthenticateWithQuickConnect",
            "",
            Some(json!({"Secret": secret})),
        )
        .await,
    )
    .await;
    assert_eq!(
        repeated["AccessToken"],
        tv_token.as_str(),
        "the same login until it expires"
    );
}

#[foxden_test_database::test]
async fn disabled_quick_connect(pool: PgPool) {
    let fixture = fixture(pool).await;
    let mut server = (*fixture.config.server()).clone();
    server.quick_connect_available = false;
    fixture.config.save_server(server).expect("save");
    assert_eq!(
        json(send(&fixture, "GET", "/QuickConnect/Enabled", "", None).await).await,
        false
    );
    let initiate = send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await;
    assert_eq!(initiate.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(text(initiate).await, "\"Quick connect is disabled\"");
    let legacy = send(&fixture, "GET", "/QuickConnect/Initiate", TV, None).await;
    assert_eq!(
        legacy.status(),
        StatusCode::UNAUTHORIZED,
        "the obsolete GET too"
    );
    let login = send(
        &fixture,
        "POST",
        "/Users/AuthenticateWithQuickConnect",
        "",
        Some(json!({"Secret": "x"})),
    )
    .await;
    assert_eq!(login.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(text(login).await, "Error processing request.");
}

/// M1 review, G: a disabled user cannot be authorized.
#[foxden_test_database::test]
async fn disabled_users_are_refused(pool: PgPool) {
    let fixture = fixture(pool.clone()).await;
    let request = json(send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await).await;
    let code = request["Code"].as_str().expect("code");
    let erin: Uuid = sqlx::query_scalar(
        "UPDATE users SET is_disabled = true WHERE username = 'erin' RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("disable");
    let authorize = format!("/QuickConnect/Authorize?code={code}&userId={erin}");
    let response = send(&fixture, "POST", &authorize, &token("admin"), None).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// Outside review (2026-12-24): wrong codes are failed logins of the
/// caller's address, so guessing waits like guessing a password.
#[foxden_test_database::test]
async fn wrong_codes_wait_like_failed_logins(pool: PgPool) {
    let fixture = fixture(pool).await;
    let request = json(send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await).await;
    let code = request["Code"].as_str().expect("code");
    let wrong = if code == "100000" { "100001" } else { "100000" };
    let guess = format!("/QuickConnect/Authorize?code={wrong}");
    for _ in 0..3 {
        let response = send(&fixture, "POST", &guess, &token("erin"), None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let held = send(&fixture, "POST", &guess, &token("erin"), None).await;
    assert_eq!(held.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(held.headers().contains_key(header::RETRY_AFTER));
    let right = format!("/QuickConnect/Authorize?code={code}");
    let response = send(&fixture, "POST", &right, &token("erin"), None).await;
    assert_eq!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the address waits, whatever the code"
    );
}

/// Audit (2026-12-25): one client cannot take every place for requests,
/// and keeps only as much of its fields as a device does.
#[foxden_test_database::test]
async fn a_client_has_a_few_requests_waiting_at_most(pool: PgPool) {
    let fixture = fixture(pool).await;
    let long = format!(
        "MediaBrowser Client=\"{}\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
        "c".repeat(100),
        "d".repeat(100),
        "i".repeat(1000),
        "v".repeat(100),
    );
    let request = json(send(&fixture, "POST", "/QuickConnect/Initiate", &long, None).await).await;
    assert_eq!(request["AppName"], "c".repeat(64));
    assert_eq!(request["DeviceName"], "d".repeat(64));
    assert_eq!(request["DeviceId"], "i".repeat(256));
    assert_eq!(request["AppVersion"], "v".repeat(32));
    for _ in 1..5 {
        let response = send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = send(&fixture, "POST", "/QuickConnect/Initiate", TV, None).await;
    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "five waiting from one address"
    );
}
