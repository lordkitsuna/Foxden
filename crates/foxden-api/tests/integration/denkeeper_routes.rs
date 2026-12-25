//! `/foxden/Denkeeper/Settings` (ADR 0081): naming the Denkeeper instance
//! against a fake one, the key kept and never answered.

use crate::common;

use axum::Json;
use axum::Router;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

/// A Denkeeper whose status route takes the key `good-key`; its
/// address, below a path.
async fn fake_denkeeper() -> String {
    let app = Router::new().route(
        "/denkeeper/api/v5/system/status",
        routing::get(|headers: HeaderMap| async move {
            let key = headers
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            if key == "good-key" {
                Json(json!({"appName": "Denkeeper", "version": "1.0.0"})).into_response()
            } else {
                StatusCode::UNAUTHORIZED.into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}/denkeeper")
}

fn json_body(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

const SETTINGS: &str = "/foxden/Denkeeper/Settings";

#[foxden_test_database::test]
async fn administrators_connect_denkeeper(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(
        (status, json_body(&body)),
        (StatusCode::OK, json!({"Address": "", "HasApiKey": false}))
    );
    let (status, _) = common::get(&f, "erin-token", SETTINGS).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");

    let address = fake_denkeeper().await;
    for (case, settings) in [
        (
            "not http",
            json!({"Address": "ftp://denkeeper.test", "ApiKey": "good-key"}),
        ),
        (
            "credentials",
            json!({"Address": "https://user:secret@denkeeper.test", "ApiKey": "good-key"}),
        ),
        ("no key", json!({"Address": address})),
        (
            "wrong key",
            json!({"Address": address, "ApiKey": "wrong-key"}),
        ),
        (
            "unreachable",
            json!({"Address": "http://127.0.0.1:9", "ApiKey": "good-key"}),
        ),
    ] {
        let (status, body) = common::post(&f, "admin-token", SETTINGS, &settings).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
        assert!(!body.contains("secret"), "{case}: {body}");
    }
    let (_, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(
        json_body(&body)["HasApiKey"],
        false,
        "refused keys are not kept"
    );

    let saved = json!({"Address": format!(" {address} "), "ApiKey": " good-key "});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &saved).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(
        json_body(&body),
        json!({"Address": address, "HasApiKey": true}),
        "trimmed, the key not answered"
    );

    // The dashboard's form posts what it read, without a key: the saved
    // one is kept (and checked again).
    let form = json!({"Address": address, "HasApiKey": true});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &form).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(json_body(&body)["HasApiKey"], true, "the key is kept");

    let (status, _) = common::post(&f, "admin-token", SETTINGS, &json!({"Address": ""})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(
        json_body(&body),
        json!({"Address": "", "HasApiKey": false}),
        "no address removes the key too"
    );
}
