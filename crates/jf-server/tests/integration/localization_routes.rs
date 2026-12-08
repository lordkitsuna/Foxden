//! Localization routes through the full HTTP shell.

use std::sync::Arc;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::ServerIdentity;
use jf_db::Database;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn open_during_the_wizard_then_signed_in_only(pool: PgPool) {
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
    let app = jf_server::app(
        state,
        &jf_server::WebFolders::below(&dirs.path().join("web")),
    );
    let get = |uri: &'static str| {
        let app = app.clone();
        async move {
            let request = Request::get(uri).body(Body::empty()).expect("request");
            app.oneshot(request).await.expect("infallible")
        }
    };

    let response = get("/Localization/ParentalRatings").await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let ratings: Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(
        ratings[0],
        serde_json::json!({ "Name": "Unrated" }),
        "nulls are omitted"
    );
    assert_eq!(
        ratings[1]["RatingScore"],
        serde_json::json!({ "score": 0, "subScore": 0 })
    );
    for uri in [
        "/Localization/Cultures",
        "/Localization/Countries",
        "/Localization/Options",
    ] {
        assert_eq!(get(uri).await.status(), StatusCode::OK, "{uri}");
    }

    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    assert_eq!(
        get("/Localization/Cultures").await.status(),
        StatusCode::UNAUTHORIZED
    );
}
