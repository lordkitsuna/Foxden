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
    assert!(shown.contains("has not set up Renard"), "{shown}");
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
    assert!(
        shown.contains(r#"name="limit" min="0" max="100" value="2""#),
        "the home Next Up's limit, 2 at first: {shown}"
    );
    let options = "/web/settings/subscriptions/options";
    let saved = send(&f, "POST", options, Some(&erin), Some("limit=5")).await;
    assert_eq!(location(&saved), "/web/settings/subscriptions?done=saved");
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains(r#"value="5""#), "{shown}");
    let too_many = send(&f, "POST", options, Some(&erin), Some("limit=101")).await;
    assert_eq!(too_many.status(), StatusCode::BAD_REQUEST);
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

/// ADR 0083: a channel of the user's own libraries (or one of its
/// videos) offers to start tracking it for the home Next Up, then to
/// stop; a series of a shared library offers neither.
#[foxden_test_database::test]
async fn a_channel_is_tracked_from_its_menu(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let [series, _season, episode, _] = crate::web_pages::save_show(&f).await;
    let erin = sign_in_erin(&f).await;
    let page = |id: foxden_core::ItemId| format!("/web/item/{}", id.as_uuid().simple());
    let shown = page_text(&f, &erin, &page(series)).await;
    assert!(!shown.contains("tracking this channel"), "shared: {shown}");

    sqlx::query(
        "UPDATE libraries SET owner_id = (SELECT id FROM users WHERE username = 'erin')
         WHERE id = $1",
    )
    .bind(f.movies.as_uuid())
    .execute(&pool)
    .await
    .expect("owned");
    let shown = page_text(&f, &erin, &page(episode)).await;
    assert!(shown.contains("Start tracking this channel"), "{shown}");
    let action = format!("/web/item/{}/tracked", episode.as_uuid().simple());
    let tracked = send(&f, "POST", &action, Some(&erin), Some("value=true")).await;
    assert_eq!(location(&tracked), page(episode));
    let shown = page_text(&f, &erin, &page(series)).await;
    assert!(
        shown.contains("Stop tracking this channel"),
        "the video tracked its channel: {shown}"
    );
    let untracked = send(&f, "POST", &action, Some(&erin), Some("value=false")).await;
    assert_eq!(location(&untracked), page(episode));
    let shown = page_text(&f, &erin, &page(series)).await;
    assert!(shown.contains("Start tracking this channel"), "{shown}");
}

/// A home card's "Stop tracking" (the hide form) on a tracked channel
/// clears the tracking instead of hiding the channel, which would also
/// drop it from its own library's Next Up (ADR 0083).
#[foxden_test_database::test]
async fn a_cards_stop_tracking_untracks_a_tracked_channel(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let [series, _season, episode, _] = crate::web_pages::save_show(&f).await;
    let erin = sign_in_erin(&f).await;
    sqlx::query(
        "UPDATE libraries SET owner_id = (SELECT id FROM users WHERE username = 'erin')
         WHERE id = $1",
    )
    .bind(f.movies.as_uuid())
    .execute(&pool)
    .await
    .expect("owned");
    let simple = |id: foxden_core::ItemId| id.as_uuid().simple().to_string();
    let tracked = format!("/web/item/{}/tracked", simple(episode));
    send(&f, "POST", &tracked, Some(&erin), Some("value=true")).await;

    let hide = format!("/web/item/{}/hidden", simple(series));
    let answer = send(
        &f,
        "POST",
        &hide,
        Some(&erin),
        Some("value=true&next=/web/"),
    )
    .await;
    assert_eq!(location(&answer), "/web/");
    let shown = page_text(&f, &erin, &format!("/web/item/{}", simple(series))).await;
    assert!(shown.contains("Start tracking this channel"), "{shown}");
    let hidden: i64 = sqlx::query_scalar("SELECT count(*) FROM hidden_resume_items")
        .fetch_one(&pool)
        .await
        .expect("hidden marks");
    assert_eq!(hidden, 0, "the channel is not hidden");
}
