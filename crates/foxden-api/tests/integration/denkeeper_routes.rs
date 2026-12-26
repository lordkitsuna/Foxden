//! `/foxden/Denkeeper/Settings` (ADR 0081): naming the Denkeeper instance
//! against a fake one, the key kept and never answered;
//! `/foxden/Denkeeper/Search` and `Commands/{id}` (P33.3).

use crate::common;

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio::net::TcpListener;

/// A Denkeeper whose status route takes the key `good-key`, and that
/// searches for episode 412 as command 31 (completed: nothing found);
/// its address, below a path.
async fn fake_denkeeper() -> String {
    let app = Router::new()
        .route(
            "/denkeeper/api/v5/command",
            routing::post(|Json(body): Json<Value>| async move {
                if body != json!({"name": "EpisodeSearch", "episodeIds": [412]}) {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                (
                    StatusCode::CREATED,
                    Json(json!({"id": 31, "status": "queued"})),
                )
                    .into_response()
            }),
        )
        .route(
            "/denkeeper/api/v5/command/{id}",
            routing::get(|Path(id): Path<i64>| async move {
                if id != 31 {
                    return StatusCode::NOT_FOUND.into_response();
                }
                Json(json!({"id": 31, "status": "completed", "message": "0 episode(s) grabbed"}))
                    .into_response()
            }),
        )
        .route(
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
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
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

#[foxden_test_database::test]
async fn administrators_start_and_follow_searches(pool: PgPool) {
    let f = common::fixture(pool).await;
    let search = json!({"EpisodeIds": [412]});
    let (status, _) = common::post(&f, "admin-token", "/foxden/Denkeeper/Search", &search).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no connection");

    let address = fake_denkeeper().await;
    let connect = json!({"Address": address, "ApiKey": "good-key"});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &connect).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = common::post(&f, "erin-token", "/foxden/Denkeeper/Search", &search).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    for refused in [
        json!({"EpisodeIds": []}),
        json!({"EpisodeIds": (1..=101).collect::<Vec<i64>>()}),
    ] {
        let (status, body) =
            common::post(&f, "admin-token", "/foxden/Denkeeper/Search", &refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    let (status, body) = common::post(&f, "admin-token", "/foxden/Denkeeper/Search", &search).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json_body(&body),
        json!({"CommandId": 31, "Progress": "Searching"})
    );
    let (status, body) = common::get(&f, "admin-token", "/foxden/Denkeeper/Commands/31").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json_body(&body),
        json!({"CommandId": 31, "Progress": "NothingFound"})
    );
    for unknown in ["32", "nonsense"] {
        let (status, _) = common::get(
            &f,
            "admin-token",
            &format!("/foxden/Denkeeper/Commands/{unknown}"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
    }
    let (status, _) = common::get(&f, "erin-token", "/foxden/Denkeeper/Commands/31").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
}

/// A server redirecting every request to `target`; its address.
async fn redirecting_denkeeper(target: String) -> String {
    let app = Router::new().fallback(move || {
        let target = target.clone();
        async move { Redirect::temporary(&target) }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[foxden_test_database::test]
async fn the_saved_key_goes_only_to_its_own_server(pool: PgPool) {
    let f = common::fixture(pool).await;
    let first = fake_denkeeper().await;
    let connect = json!({"Address": first, "ApiKey": "good-key"});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &connect).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let second = fake_denkeeper().await;
    let moved = json!({"Address": second});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &moved).await;
    assert_eq!(
        (status, body.contains("Enter the API key again")),
        (StatusCode::BAD_REQUEST, true),
        "another port: the key is asked for again: {body}"
    );
    let (_, body) = common::get(&f, "admin-token", SETTINGS).await;
    assert_eq!(
        json_body(&body)["Address"],
        json!(first),
        "nothing was saved"
    );
    let retyped = json!({"Address": second, "ApiKey": "good-key"});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &retyped).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "typed again: {body}");

    let redirecting = redirecting_denkeeper(format!("{second}/api/v5/system/status")).await;
    let redirected = json!({"Address": redirecting, "ApiKey": "good-key"});
    let (status, body) = common::post(&f, "admin-token", SETTINGS, &redirected).await;
    assert_eq!(
        (status, body.contains("redirect")),
        (StatusCode::BAD_REQUEST, true),
        "a redirect is not followed with the key: {body}"
    );
}
