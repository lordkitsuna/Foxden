//! P33.1: the Denkeeper connection on the dashboard (ADR 0081).

use axum::Json;
use axum::Router;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing;
use serde_json::json;
use sqlx::PgPool;

use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::send;
use crate::web_pages::sign_in_erin;

/// A Denkeeper that takes the key `good-key`; its address.
async fn fake_denkeeper() -> String {
    let app = Router::new().route(
        "/api/v5/system/status",
        routing::get(|headers: HeaderMap| async move {
            if headers
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
                == Some("good-key")
            {
                Json(json!({"appName": "Denkeeper"})).into_response()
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
    format!("http://{address}")
}

#[foxden_test_database::test]
async fn administrators_connect_denkeeper_on_the_dashboard(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let erin = sign_in_erin(&f).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let dashboard = "/web/dashboard/denkeeper";
    let shown = page_text(&f, &erin, dashboard).await;
    assert!(shown.contains(r#"name="Address""#), "{shown}");
    assert!(
        shown.contains(r#"type="password" name="ApiKey""#),
        "the key is a password field: {shown}"
    );

    let address = fake_denkeeper().await;
    let encoded = address.replace(':', "%3A").replace('/', "%2F");
    let saved = send(
        &f,
        "POST",
        dashboard,
        Some(&erin),
        Some(&format!("Address={encoded}&ApiKey=good-key")),
    )
    .await;
    assert_eq!(location(&saved), dashboard);
    let shown = page_text(&f, &erin, dashboard).await;
    assert!(shown.contains(&address), "{shown}");
    assert!(!shown.contains("good-key"), "the key is not shown: {shown}");

    // Saving again with the key left empty keeps it (Denkeeper is asked
    // with it again).
    let kept = send(
        &f,
        "POST",
        dashboard,
        Some(&erin),
        Some(&format!("Address={encoded}&ApiKey=")),
    )
    .await;
    assert_eq!(location(&kept), dashboard);
}
