//! Branding options and custom CSS through the full HTTP shell.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use jf_api::AppState;
use jf_api::BrandingOptions;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::ServerIdentity;
use jf_db::Database;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

struct Fixture {
    app: Router,
    config: Arc<ConfigStore>,
    _dirs: TempDir,
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let state = AppState::new(
        Arc::clone(&config),
        Database::from_pool(pool).await.expect("database"),
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: jf_server::app(
            state,
            &jf_server::WebFolders::below(&dirs.path().join("web")),
        ),
        config,
        _dirs: dirs,
    }
}

async fn get(fixture: &Fixture, uri: &str, accept: Option<&str>) -> Response {
    let mut request = Request::get(uri);
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT, accept);
    }
    let request = request.body(Body::empty()).expect("request");
    fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn defaults_are_empty(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = get(&fixture, "/Branding/Configuration", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "{\"SplashscreenEnabled\":false}");
    for uri in ["/Branding/Css", "/Branding/Css.css"] {
        let response = get(&fixture, uri, None).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{uri}: empty CSS is 200, not 204"
        );
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/css; charset=utf-8"
        );
        assert_eq!(text(response).await, "");
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn saved_branding_is_served(pool: PgPool) {
    let fixture = fixture(pool).await;
    fixture
        .config
        .save_branding(BrandingOptions {
            login_disclaimer: Some("Be nice".to_owned()),
            custom_css: Some("body { color: red; }".to_owned()),
            splashscreen_enabled: true,
            splashscreen_location: None,
        })
        .expect("save");
    let response = get(&fixture, "/Branding/Configuration", None).await;
    let options: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(options["LoginDisclaimer"], "Be nice");
    assert_eq!(options["SplashscreenEnabled"], true);
    // [Produces("text/css")]: CSS whatever the client accepts.
    let response = get(&fixture, "/Branding/Css", Some("application/json")).await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/css; charset=utf-8"
    );
    assert_eq!(text(response).await, "body { color: red; }");
    // Reopened from disk.
    let reopened = ConfigStore::open(fixture._dirs.path()).expect("reopen");
    assert_eq!(
        reopened.branding().login_disclaimer.as_deref(),
        Some("Be nice")
    );
}
