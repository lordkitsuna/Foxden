//! Authentication and policies through test-only routes.

use std::net::IpAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::routing;
use foxden_api::AppState;
use foxden_api::Authorized;
use foxden_api::ClientOrigin;
use foxden_api::ConfigStore;
use foxden_api::DefaultPolicy;
use foxden_api::FirstTimeSetupOrElevated;
use foxden_api::LocalAccessOrRequiresElevation;
use foxden_api::RequiresElevation;
use foxden_api::ServerEnvironment;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    config: Arc<ConfigStore>,
    _dirs: TempDir,
}

#[derive(Clone, Copy)]
enum Kind {
    Plain,
    Admin,
    Disabled,
}

async fn add_user(pool: &PgPool, database: &Database, name: &str, kind: Kind, token: &str) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    let flag = match kind {
        Kind::Plain => None,
        Kind::Admin => Some("UPDATE users SET is_administrator = true WHERE id = $1"),
        Kind::Disabled => Some("UPDATE users SET is_disabled = true WHERE id = $1"),
    };
    if let Some(statement) = flag {
        sqlx::query(statement)
            .bind(id)
            .execute(pool)
            .await
            .expect("flag");
    }
    database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: token,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: name,
        })
        .await
        .expect("device");
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    add_user(&pool, &database, "user", Kind::Plain, "user-token").await;
    add_user(&pool, &database, "admin", Kind::Admin, "admin-token").await;
    add_user(&pool, &database, "off", Kind::Disabled, "off-token").await;
    database
        .api_keys()
        .create("Sonarr", "key-token")
        .await
        .expect("key");
    let state = AppState::new(
        Arc::clone(&config),
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    let app = Router::new()
        .route(
            "/default",
            routing::get(|_: Authorized<DefaultPolicy>| async { "ok" }),
        )
        .route(
            "/admin",
            routing::get(|_: Authorized<RequiresElevation>| async { "ok" }),
        )
        .route(
            "/setup",
            routing::get(|_: Authorized<FirstTimeSetupOrElevated>| async { "ok" }),
        )
        .route(
            "/local",
            routing::get(|_: Authorized<LocalAccessOrRequiresElevation>| async { "ok" }),
        )
        .with_state(state);
    Fixture {
        app,
        config,
        _dirs: dirs,
    }
}

async fn status(
    fixture: &Fixture,
    uri: &str,
    token: Option<&str>,
    from: Option<&str>,
) -> StatusCode {
    let mut request = Request::get(uri);
    if let Some(token) = token {
        request = request.header("Authorization", format!("MediaBrowser Token=\"{token}\""));
    }
    let mut request = request.body(Body::empty()).expect("request");
    if let Some(from) = from {
        let mut origin = ClientOrigin::unknown();
        origin.remote_ip = from.parse::<IpAddr>().expect("ip");
        request.extensions_mut().insert(origin);
    }
    let response = fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    if status.is_client_error() {
        assert!(body.is_empty(), "{uri}: challenge/forbid have no body");
    }
    status
}

#[foxden_test_database::test]
async fn default_policy(pool: PgPool) {
    let fixture = fixture(pool).await;
    assert_eq!(
        status(&fixture, "/default", None, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "/default", Some("nope"), None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "/default", Some("off-token"), None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "/default", Some("user-token"), None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&fixture, "/default", Some("key-token"), None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&fixture, "/default?api_key=user-token", None, None).await,
        StatusCode::OK
    );
}

#[foxden_test_database::test]
async fn elevation_and_setup(pool: PgPool) {
    let fixture = fixture(pool).await;
    assert_eq!(
        status(&fixture, "/admin", Some("user-token"), None).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&fixture, "/admin", Some("admin-token"), None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&fixture, "/admin", Some("key-token"), None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&fixture, "/setup", None, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "/setup", Some("user-token"), None).await,
        StatusCode::FORBIDDEN
    );

    let mut server = (*fixture.config.server()).clone();
    server.is_startup_wizard_completed = false;
    fixture.config.save_server(server).expect("save");
    assert_eq!(status(&fixture, "/setup", None, None).await, StatusCode::OK);
}

#[foxden_test_database::test]
async fn lan_rules_use_the_client_origin(pool: PgPool) {
    let fixture = fixture(pool).await;
    let lan = Some("192.168.1.20");
    let internet = Some("203.0.113.9");
    assert_eq!(status(&fixture, "/local", None, lan).await, StatusCode::OK);
    assert_eq!(
        status(&fixture, "/local", None, internet).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "/local", Some("user-token"), internet).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&fixture, "/local", Some("admin-token"), internet).await,
        StatusCode::OK
    );
    // Users have remote access by default.
    assert_eq!(
        status(&fixture, "/default", Some("user-token"), internet).await,
        StatusCode::OK
    );
}
