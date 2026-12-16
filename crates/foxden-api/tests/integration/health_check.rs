//! `/health`: Jellyfin's health check, which follows the database.

use crate::common;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use sqlx::PgPool;
use tower::ServiceExt;

#[foxden_test_database::test]
async fn health_follows_the_database(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "", "/health").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "Healthy"),
        "database up"
    );
    let response = f
        .app
        .clone()
        .oneshot(
            Request::get("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("infallible");
    let cache_control = response.headers().get(header::CACHE_CONTROL);
    assert_eq!(
        cache_control.map(|value| value.as_bytes()),
        Some(&b"no-store, no-cache"[..]),
        "never cached"
    );

    f.database.close().await;
    let (status, body) = common::get(&f, "", "/health").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, "Unhealthy"),
        "database gone"
    );
}
