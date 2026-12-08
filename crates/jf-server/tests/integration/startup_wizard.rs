//! The startup wizard end to end through the full HTTP shell.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_auth::PasswordHash;
use jf_core::ServerIdentity;
use jf_db::Database;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

struct Fixture {
    app: Router,
    config: Arc<ConfigStore>,
    database: Database,
    _dirs: TempDir,
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let database = Database::from_pool(pool).await.expect("database");
    let mut environment = ServerEnvironment::for_dir(dirs.path());
    environment.account_name = Some("jellyfin".to_owned());
    let state = AppState::new(
        Arc::clone(&config),
        database.clone(),
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(environment),
    );
    Fixture {
        app: jf_server::app(
            state,
            &jf_server::WebFolders::below(&dirs.path().join("web")),
        ),
        config,
        database,
        _dirs: dirs,
    }
}

async fn send(fixture: &Fixture, method: &str, uri: &str, json: Option<&str>) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if json.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let body = json.map_or_else(Body::empty, |json| Body::from(json.to_owned()));
    let request = request.body(body).expect("request");
    fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
}

async fn json(response: Response) -> Value {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("JSON")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn walks_the_wizard(pool: PgPool) {
    let fixture = fixture(pool).await;

    // Language and metadata settings.
    let response = send(&fixture, "GET", "/Startup/Configuration", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let configuration = json(response).await;
    assert_eq!(configuration["UICulture"], "en-US");
    let update = r#"{"ServerName":"Media","UICulture":"de","MetadataCountryCode":"DE","PreferredMetadataLanguage":null}"#;
    let response = send(&fixture, "POST", "/Startup/Configuration", Some(update)).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let server = fixture.config.server();
    assert_eq!(
        (server.server_name.as_str(), server.ui_culture.as_str()),
        ("Media", "de")
    );
    assert_eq!(
        server.preferred_metadata_language, "",
        "null is stored as empty"
    );

    // The first user appears on first read, then gets a name and password.
    let user = json(send(&fixture, "GET", "/Startup/User", None).await).await;
    assert_eq!(user, serde_json::json!({ "Name": "jellyfin" }));
    let alias = json(send(&fixture, "GET", "/Startup/FirstUser", None).await).await;
    assert_eq!(alias, user);
    let blank = send(
        &fixture,
        "POST",
        "/Startup/User",
        Some(r#"{"Name":"erin","Password":" "}"#),
    )
    .await;
    assert_eq!(blank.status(), StatusCode::BAD_REQUEST);
    assert_eq!(text(blank).await, "\"Password must not be empty\"");
    let invalid = send(
        &fixture,
        "POST",
        "/Startup/User",
        Some(r#"{"Name":"bad name!","Password":"pw"}"#),
    )
    .await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(text(invalid).await, "Error processing request.");
    let response = send(
        &fixture,
        "POST",
        "/Startup/User",
        Some(r#"{"Name":"erin","Password":"hunter2"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let first = fixture
        .database
        .users()
        .first()
        .await
        .expect("query")
        .expect("user");
    assert_eq!(first.username, "erin");
    let stored = fixture
        .database
        .users()
        .password_hash(first.id)
        .await
        .expect("q")
        .expect("hash");
    assert!(
        PasswordHash::parse(&stored)
            .expect("parse")
            .verify("hunter2")
            .expect("verify")
    );

    // Remote access, then completion closes the wizard to anonymous clients.
    let response = send(
        &fixture,
        "POST",
        "/Startup/RemoteAccess",
        Some(r#"{"EnableRemoteAccess":false}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!fixture.config.network().enable_remote_access);
    assert_eq!(
        send(&fixture, "POST", "/Startup/Complete", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert!(fixture.config.server().is_startup_wizard_completed);
    assert_eq!(
        send(&fixture, "GET", "/Startup/Configuration", None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn bodies_follow_mvc(pool: PgPool) {
    let fixture = fixture(pool).await;
    let missing = send(&fixture, "POST", "/Startup/Configuration", Some("")).await;
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
    let problem = json(missing).await;
    assert_eq!(
        problem["errors"][""][0],
        "A non-empty request body is required."
    );
    assert_eq!(
        problem["errors"]["startupConfiguration"][0],
        "The startupConfiguration field is required."
    );
    let unsupported = send(&fixture, "POST", "/Startup/RemoteAccess", None).await;
    assert_eq!(unsupported.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(json(unsupported).await["title"], "Unsupported Media Type");
    let no_user = send(
        &fixture,
        "POST",
        "/Startup/User",
        Some(r#"{"Name":"x","Password":"y"}"#),
    )
    .await;
    assert_eq!(no_user.status(), StatusCode::NOT_FOUND);
}
