//! P33.1: the Denkeeper connection on the dashboard; P33.2: what it
//! says of a gap before the next episode (ADR 0081), asked by the
//! player island: the page carries the question and does not wait.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::web_pages::Fixture;
use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::save_show;
use crate::web_pages::send;
use crate::web_pages::sign_in_erin;
use crate::web_pages::text;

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

/// The fake Denkeeper's season and how often it was asked about series
/// and episodes.
#[derive(Clone)]
struct FakeSeries {
    season_one: Value,
    asked: Arc<AtomicUsize>,
}

/// A Denkeeper whose series 7 holds episode 101 and lists `season_one`
/// as its first season; with `knows_series` false it has no such
/// episode. Its address, and how often it was asked about episodes.
async fn fake_series(season_one: Value, knows_series: bool) -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let state = FakeSeries {
        season_one,
        asked: Arc::clone(&asked),
    };
    let app =
        Router::new()
            .route(
                "/api/v5/system/status",
                routing::get(|| async { Json(json!({"appName": "Denkeeper"})) }),
            )
            .route(
                "/api/v5/episode/{id}",
                routing::get(
                    move |State(fake): State<FakeSeries>, Path(id): Path<i64>| async move {
                        fake.asked.fetch_add(1, Ordering::SeqCst);
                        if knows_series && id == 101 {
                            Json(json!({"id": 101, "seriesId": 7, "seasonNumber": 1,
                        "episodeNumber": 1, "hasFile": true, "monitored": true}))
                            .into_response()
                        } else {
                            StatusCode::NOT_FOUND.into_response()
                        }
                    },
                ),
            )
            .route(
                "/api/v5/episode",
                routing::get(
                    |State(fake): State<FakeSeries>,
                     Query(query): Query<HashMap<String, String>>| async move {
                        fake.asked.fetch_add(1, Ordering::SeqCst);
                        let asked = (query.get("seriesId"), query.get("seasonNumber"));
                        if asked == (Some(&"7".to_owned()), Some(&"1".to_owned())) {
                            Json(fake.season_one).into_response()
                        } else {
                            Json(json!([])).into_response()
                        }
                    },
                ),
            )
            .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}"), asked)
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

/// `GET path` (relative, as the player asks it) with the token in
/// `cookie`; the status and the body.
async fn ask(f: &Fixture, cookie: &str, path: &str) -> (StatusCode, String) {
    let token = cookie
        .split("; ")
        .find_map(|part| part.strip_prefix("foxden_token="))
        .expect("a token cookie");
    let request = Request::get(format!("/{path}"))
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    (status, text(response).await)
}

#[foxden_test_database::test]
async fn the_player_asks_denkeeper_what_a_gap_is(pool: PgPool) {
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
    let id = first.as_uuid().simple();
    let page = format!("/web/item/{id}");
    let question = format!("foxden/Denkeeper/Episodes?episodeId={id}&season=1&first=2&last=3");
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

    let shown = page_text(&f, &erin, &page).await;
    assert!(
        shown.contains("&quot;missing&quot;:&quot;Not in the library: S1:E2-3&quot;"),
        "the numbers' warning, until Denkeeper says otherwise: {shown}"
    );
    assert!(
        shown.contains("season=1&amp;first=2&amp;last=3")
            && shown.contains("foxden/Denkeeper/Episodes?episodeId="),
        "the player's question: {shown}"
    );
    assert!(
        shown.contains("&quot;not_scanned&quot;:&quot;Not scanned yet: {0}&quot;"),
        "the words of Denkeeper's answers: {shown}"
    );
    let (status, _) = ask(&f, &erin, &question).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no connection");

    let season = json!([
        listed(1, true, true, true),
        listed(2, true, false, true),
        listed(3, false, false, true),
        listed(4, true, true, true),
    ]);
    let (address, asked) = fake_series(season, true).await;
    connect(address).await;
    page_text(&f, &erin, &page).await;
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "the page does not wait for Denkeeper"
    );
    let (status, body) = ask(&f, &erin, &question).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        answer,
        json!({"Episodes": [
            {"SeasonNumber": 1, "EpisodeNumber": 2, "Status": "Missing", "DenkeeperId": 102},
            {"SeasonNumber": 1, "EpisodeNumber": 3, "Status": "NotAired", "DenkeeperId": 103}
        ], "CanSearch": true}),
        "2 is missing, 3 has not aired"
    );

    sqlx::query("UPDATE users SET is_administrator = false WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("not an administrator");
    let (_, body) = ask(&f, &erin, &question).await;
    assert!(
        body.contains("\"CanSearch\":false"),
        "others see the warning without the search: {body}"
    );
    for season in [0, 3, -1] {
        let other = format!("foxden/Denkeeper/Episodes?episodeId={id}&season={season}");
        let (status, _) = ask(&f, &erin, &other).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "season {season}: only the episode's own and the next"
        );
    }
    let next = format!("foxden/Denkeeper/Episodes?episodeId={id}&season=2");
    let (status, body) = ask(&f, &erin, &next).await;
    assert_eq!(status, StatusCode::OK, "the next season: {body}");

    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("an administrator again");
    let (address, _) = fake_series(json!([]), false).await;
    connect(address).await;
    let (status, _) = ask(&f, &erin, &question).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a series Denkeeper does not have: the numbers decide"
    );
}
