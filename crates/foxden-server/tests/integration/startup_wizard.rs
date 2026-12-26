//! The startup wizard end to end through the full HTTP shell.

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
        app: foxden_server::app(state, &dirs.path().join("web")),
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

#[foxden_test_database::test]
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

#[foxden_test_database::test]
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

/// `request` with the headers a browser adds: the page's `origin`, and
/// `Sec-Fetch-Site` when `site` is given.
async fn send_from(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    origin: &str,
    site: Option<&str>,
) -> StatusCode {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "media.example:8096")
        .header(header::ORIGIN, origin);
    if let Some(site) = site {
        request = request.header("sec-fetch-site", site);
    }
    let response = fixture
        .app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("infallible");
    response.status()
}

#[foxden_test_database::test]
async fn other_sites_cannot_drive_the_open_wizard(pool: PgPool) {
    let fixture = fixture(pool).await;
    for uri in ["/Startup/Configuration", "/Environment/Drives"] {
        let cross_site = send_from(
            &fixture,
            "GET",
            uri,
            "https://evil.example",
            Some("cross-site"),
        )
        .await;
        assert_eq!(cross_site, StatusCode::UNAUTHORIZED, "{uri}, cross-site");
        let other_origin = send_from(&fixture, "GET", uri, "https://evil.example", None).await;
        assert_eq!(
            other_origin,
            StatusCode::UNAUTHORIZED,
            "{uri}, another origin without fetch metadata"
        );
        let own = send_from(&fixture, "GET", uri, "http://media.example:8096", None).await;
        assert_eq!(own, StatusCode::OK, "{uri}, the server's own origin");
        let same_origin = send_from(
            &fixture,
            "GET",
            uri,
            "https://media.example",
            Some("same-origin"),
        )
        .await;
        assert_eq!(
            same_origin,
            StatusCode::OK,
            "{uri}, the browser says same-origin (behind a proxy)"
        );
    }
    let completed = send_from(
        &fixture,
        "POST",
        "/Startup/Complete",
        "https://evil.example",
        Some("cross-site"),
    )
    .await;
    assert_eq!(completed, StatusCode::UNAUTHORIZED);
    assert!(
        !fixture.config.server().is_startup_wizard_completed,
        "still open"
    );
}
