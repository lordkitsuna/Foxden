//! P20.9b: the rustpiped address on the dashboard, and a user linking
//! their rustpiped account from their settings.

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
use crate::web_pages::send_from;
use crate::web_pages::sign_in_erin;

/// A rustpiped that knows the key `good-key`; its address.
async fn fake_rustpiped() -> String {
    let app = Router::new().route(
        "/x/subscriptions",
        routing::get(|headers: HeaderMap| async move {
            if headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                == Some("Key good-key")
            {
                Json(json!([])).into_response()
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
async fn a_user_links_rustpiped_from_their_settings(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let erin = sign_in_erin(&f).await;
    let page = "/web/settings/subscriptions";
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains("has not set up rustpiped"), "{shown}");
    assert!(!shown.contains(r#"name="key""#), "no form: {shown}");

    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let dashboard = "/web/dashboard/subscriptions";
    let settings = page_text(&f, &erin, dashboard).await;
    assert!(settings.contains(r#"name="Address""#), "{settings}");
    let address = fake_rustpiped().await;
    let form = format!(
        "Address={}",
        address.replace(':', "%3A").replace('/', "%2F")
    );
    let saved = send(&f, "POST", dashboard, Some(&erin), Some(&form)).await;
    assert_eq!(location(&saved), dashboard);

    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains(r#"name="key""#), "{shown}");
    let forged = send_from(
        &f,
        "POST",
        page,
        Some(&erin),
        Some("key=good-key"),
        "cross-site",
    )
    .await;
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
    let refused = send(&f, "POST", page, Some(&erin), Some("key=wrong-key")).await;
    assert_eq!(
        location(&refused),
        "/web/settings/subscriptions?done=refused"
    );
    let linked = send(&f, "POST", page, Some(&erin), Some("key=good-key")).await;
    assert_eq!(location(&linked), "/web/settings/subscriptions?done=linked");
    let shown = page_text(&f, &erin, "/web/settings/subscriptions?done=linked").await;
    assert!(shown.contains("account is linked"), "{shown}");
    assert!(!shown.contains("good-key"), "the key is not shown: {shown}");
    let home = page_text(&f, &erin, "/web/").await;
    assert!(home.contains("Subscriptions"), "the library: {home}");

    let unlinked = send(
        &f,
        "POST",
        "/web/settings/subscriptions/unlink",
        Some(&erin),
        None,
    )
    .await;
    assert_eq!(
        location(&unlinked),
        "/web/settings/subscriptions?done=unlinked"
    );
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains("Link</button>"), "{shown}");
}
