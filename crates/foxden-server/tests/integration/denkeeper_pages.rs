//! P33.1: the Denkeeper connection on the dashboard; P33.2: what it
//! says of a gap before the next episode (ADR 0081).

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;

use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::save_show;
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

/// A Denkeeper whose series 7 holds episode 101 and lists `season_one`
/// as its first season; with `knows_series` false it has no such
/// episode. Its address.
async fn fake_series(season_one: Value, knows_series: bool) -> String {
    let app =
        Router::new()
            .route(
                "/api/v5/system/status",
                routing::get(|| async { Json(json!({"appName": "Denkeeper"})) }),
            )
            .route(
                "/api/v5/episode/{id}",
                routing::get(move |Path(id): Path<i64>| async move {
                    if knows_series && id == 101 {
                        Json(json!({"id": 101, "seriesId": 7, "seasonNumber": 1,
                        "episodeNumber": 1, "hasFile": true, "monitored": true}))
                        .into_response()
                    } else {
                        StatusCode::NOT_FOUND.into_response()
                    }
                }),
            )
            .route(
                "/api/v5/episode",
                routing::get(
                    |State(season_one): State<Value>,
                     Query(query): Query<HashMap<String, String>>| async move {
                        let asked = (query.get("seriesId"), query.get("seasonNumber"));
                        if asked == (Some(&"7".to_owned()), Some(&"1".to_owned())) {
                            Json(season_one).into_response()
                        } else {
                            Json(json!([])).into_response()
                        }
                    },
                ),
            )
            .with_state(season_one);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

/// Denkeeper's episode `number` of season 1.
fn listed(number: i32, aired: bool, has_file: bool, monitored: bool) -> Value {
    let mut episode = json!({"id": 100 + number, "seriesId": 7, "seasonNumber": 1,
        "episodeNumber": number, "hasFile": has_file, "monitored": monitored});
    if aired {
        episode["airDateUtc"] = json!("2020-01-01T00:00:00Z");
    }
    episode
}

#[foxden_test_database::test]
async fn denkeeper_tells_what_a_gap_is(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let erin = sign_in_erin(&f).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let [_, _, first, second] = save_show(&f).await;
    // Episodes 1 and 4 are in the library; 1's NFO named Denkeeper's 101.
    sqlx::query("UPDATE items SET index_number = 4 WHERE id = $1")
        .bind(second.as_uuid())
        .execute(&pool)
        .await
        .expect("renumbered");
    sqlx::query(
        "INSERT INTO item_provider_ids (item_id, provider, value) VALUES ($1, 'sonarr', '101')",
    )
    .bind(first.as_uuid())
    .execute(&pool)
    .await
    .expect("a sonarr id");
    let page = format!("/web/item/{}", first.as_uuid().simple());
    let connect = async |address: String| {
        let encoded = address.replace(':', "%3A").replace('/', "%2F");
        let saved = send(
            &f,
            "POST",
            "/web/dashboard/denkeeper",
            Some(&erin),
            Some(&format!("Address={encoded}&ApiKey=good-key")),
        )
        .await;
        assert_eq!(location(&saved), "/web/dashboard/denkeeper", "connected");
    };
    let warning = |text: &str| format!("&quot;missing&quot;:&quot;{text}&quot;");

    let numbers = page_text(&f, &erin, &page).await;
    assert!(
        numbers.contains(&warning("Not in the library: S1:E2-3")),
        "no connection: the numbers decide: {numbers}"
    );

    let season = json!([
        listed(1, true, true, true),
        listed(2, true, false, true),
        listed(3, false, false, true),
        listed(4, true, true, true),
    ]);
    connect(fake_series(season, true).await).await;
    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains(&warning("Not in the library: S1:E2")),
        "3 has not aired: {shown}"
    );
    let offer = "&quot;search&quot;:{&quot;episode_ids&quot;:[102]";
    assert!(
        shown.contains(offer),
        "an administrator may search for 2: {shown}"
    );

    let season = json!([listed(2, true, false, false), listed(3, true, true, true)]);
    connect(fake_series(season, true).await).await;
    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains(&warning("Not scanned yet: S1:E3")),
        "a file not scanned yet comes before one not wanted: {shown}"
    );
    assert!(
        shown.contains("&quot;search&quot;:null"),
        "nothing to search for: {shown}"
    );

    let season = json!([listed(2, true, false, false)]);
    connect(fake_series(season, true).await).await;
    let shown = page_text(&f, &erin, &page).await;
    assert!(shown.contains(&warning("Not wanted: S1:E2")), "{shown}");

    let season = json!([listed(2, false, false, true)]);
    connect(fake_series(season, true).await).await;
    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains("&quot;missing&quot;:null"),
        "not aired, 3 not listed: plays on: {shown}"
    );

    let season = json!([listed(2, true, false, true)]);
    connect(fake_series(season, true).await).await;
    sqlx::query("UPDATE users SET is_administrator = false WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("not an administrator");
    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains(&warning("Not in the library: S1:E2"))
            && shown.contains("&quot;search&quot;:null"),
        "others see the warning without the search: {shown}"
    );
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");

    connect(fake_series(json!([]), false).await).await;
    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains(&warning("Not in the library: S1:E2-3")),
        "a series Denkeeper does not have: the numbers decide: {shown}"
    );
}
