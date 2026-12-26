//! `DenkeeperClient` and `DenkeeperEpisodes` against a fake Denkeeper
//! answering as its `/api/v5` does (ADR 0081).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::routing;
use foxden_core::ProviderIds;
use foxden_providers::DenkeeperClient;
use foxden_providers::DenkeeperEpisodes;
use foxden_providers::DenkeeperError;
use foxden_providers::DenkeeperKey;
use foxden_providers::SearchProgress;
use foxden_providers::SeriesLookup;
use serde_json::json;
use tokio::task::JoinSet;

const KEY: &str = "limited-key";

/// How many episode lists the fake was asked for.
#[derive(Clone, Default)]
struct Asked {
    lists: Arc<AtomicUsize>,
}

fn key_is_right(headers: &HeaderMap) -> bool {
    headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        == Some(KEY)
}

/// A Denkeeper with series 7 (tvdb 81189) and series 8 (tmdb 1399,
/// imdb tt0944947); episode 412 is series 7's S1E5. `forbidden-key` may
/// use nothing.
async fn fake_denkeeper(asked: Asked) -> String {
    let app = Router::new()
        .route(
            "/api/v5/episode/{id}",
            routing::get(|headers: HeaderMap, Path(id): Path<i64>| async move {
                if !key_is_right(&headers) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                if id != 412 {
                    return StatusCode::NOT_FOUND.into_response();
                }
                Json(json!({"id": 412, "seriesId": 7, "seasonNumber": 1, "episodeNumber": 5,
                    "hasFile": false, "monitored": true})).into_response()
            }),
        )
        .route(
            "/api/v5/episode",
            routing::get(
                |State(asked): State<Asked>,
                 headers: HeaderMap,
                 Query(query): Query<HashMap<String, String>>| async move {
                    if !key_is_right(&headers) {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    asked.lists.fetch_add(1, Ordering::SeqCst);
                    let (Some(series), Some(season)) =
                        (query.get("seriesId"), query.get("seasonNumber"))
                    else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };
                    Json(json!([
                        {"id": 411, "seriesId": series.parse::<i64>().expect("a number"),
                         "seasonNumber": season.parse::<i32>().expect("a number"), "episodeNumber": 4,
                         "airDateUtc": "2025-01-27T02:00:00Z", "hasFile": true, "monitored": true,
                         "title": "Four", "runtime": 24, "unverifiedSceneNumbering": false},
                        {"id": 412, "seriesId": 7, "seasonNumber": 1, "episodeNumber": 5,
                         "airDateUtc": "2025-02-03T02:00:00Z", "hasFile": false, "monitored": true}
                    ]))
                    .into_response()
                },
            ),
        )
        .route(
            "/api/v5/series",
            routing::get(
                |headers: HeaderMap, Query(query): Query<HashMap<String, String>>| async move {
                    if !key_is_right(&headers) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    let all = json!([
                        {"id": 7, "tvdbId": 81189, "tmdbId": 0, "title": "Seven"},
                        {"id": 8, "tvdbId": 0, "tmdbId": 1399, "imdbId": "tt0944947"}
                    ]);
                    let answer = match query.get("tvdbId").map(String::as_str) {
                        Some("81189") => json!([all[0]]),
                        Some(_) => json!([]),
                        None => all,
                    };
                    Json(answer).into_response()
                },
            ),
        )
        .route(
            "/api/v5/command",
            routing::post(|headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                if !key_is_right(&headers) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                let asked_for = (&body["name"], &body["episodeIds"]);
                if asked_for != (&json!("EpisodeSearch"), &json!([412])) {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                (
                    StatusCode::CREATED,
                    Json(json!({"id": 31, "name": "EpisodeSearch", "status": "queued",
                        "queued": "2026-01-01T00:00:00Z", "body": body})),
                )
                    .into_response()
            }),
        )
        .route(
            "/api/v5/command/{id}",
            routing::get(|Path(id): Path<i64>| async move {
                if id != 31 {
                    return StatusCode::NOT_FOUND.into_response();
                }
                Json(json!({"id": 31, "name": "EpisodeSearch", "status": "completed",
                    "message": "1 episode(s) grabbed"}))
                .into_response()
            }),
        )
        .with_state(asked);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

fn client(address: &str, key: &str) -> DenkeeperClient {
    let http = DenkeeperClient::http_client("foxden-test").expect("an HTTP client");
    DenkeeperClient::try_new(&http, address, &DenkeeperKey::new(key.to_owned())).expect("a client")
}

fn ids(pairs: &[(&str, &str)]) -> ProviderIds {
    let mut ids = ProviderIds::default();
    for (provider, id) in pairs {
        ids.set(provider, id);
    }
    ids
}

#[tokio::test]
async fn series_are_found_by_episode_then_provider_ids() {
    let address = fake_denkeeper(Asked::default()).await;
    let denkeeper = client(&address, KEY);
    let none = ProviderIds::default();
    for (case, episode, series, expected) in [
        (
            "the NFO's sonarr id",
            ids(&[("sonarr", "412")]),
            none.clone(),
            Some(7),
        ),
        (
            "tvdb",
            ids(&[("sonarr", "999")]),
            ids(&[("Tvdb", "81189")]),
            Some(7),
        ),
        ("tmdb", none.clone(), ids(&[("Tmdb", "1399")]), Some(8)),
        ("imdb", none.clone(), ids(&[("Imdb", "TT0944947")]), Some(8)),
        (
            "unknown",
            none.clone(),
            ids(&[("Tvdb", "5"), ("Tmdb", "6")]),
            None,
        ),
        ("no ids", none.clone(), none.clone(), None),
    ] {
        let found = denkeeper.find_series(&episode, &series).await;
        assert_eq!(found, Ok(expected), "{case}");
    }
    let refused = client(&address, "wrong-key")
        .find_series(&ids(&[("sonarr", "412")]), &none)
        .await;
    assert_eq!(refused, Err(DenkeeperError::Unauthorized));
}

#[tokio::test]
async fn seasons_are_kept_briefly() {
    let asked = Asked::default();
    let address = fake_denkeeper(asked.clone()).await;
    let denkeeper = client(&address, KEY);
    let episodes = DenkeeperEpisodes::default();
    let episode_ids = ids(&[("sonarr", "412")]);
    let series_ids = ProviderIds::default();
    let lookup = SeriesLookup {
        key: "series-a",
        episode: &episode_ids,
        series: &series_ids,
    };
    let listed = episodes
        .season(&denkeeper, lookup, 1)
        .await
        .expect("an answer")
        .expect("series 7");
    let numbers: Vec<i32> = listed
        .iter()
        .map(|episode| episode.episode_number)
        .collect();
    assert_eq!(numbers, [4, 5]);
    episodes
        .season(&denkeeper, lookup, 1)
        .await
        .expect("an answer");
    assert_eq!(asked.lists.load(Ordering::SeqCst), 1, "the second is kept");
    episodes.forget();
    episodes
        .season(&denkeeper, lookup, 1)
        .await
        .expect("an answer");
    assert_eq!(asked.lists.load(Ordering::SeqCst), 2, "forgotten");

    let unknown_ids = ids(&[("Tvdb", "5")]);
    let unknown = SeriesLookup {
        key: "series-b",
        episode: &series_ids,
        series: &unknown_ids,
    };
    assert_eq!(
        episodes.season(&denkeeper, unknown, 1).await,
        Ok(None),
        "Denkeeper does not have it"
    );
    let forbidden = client(&address, "forbidden-key");
    let other = SeriesLookup {
        key: "series-c",
        episode: &ProviderIds::default(),
        series: &ids(&[("Tvdb", "81189")]),
    };
    assert_eq!(
        episodes.season(&forbidden, other, 1).await,
        Err(DenkeeperError::Unauthorized),
        "a refused key is an error, not an unknown series"
    );
}

#[tokio::test]
async fn searches_are_started_and_followed() {
    let address = fake_denkeeper(Asked::default()).await;
    let denkeeper = client(&address, KEY);
    let started = denkeeper.search_episodes(&[412]).await.expect("a search");
    assert_eq!(
        (started.id, started.progress()),
        (31, SearchProgress::Searching)
    );
    let ended = denkeeper.command(31).await.expect("the search");
    assert_eq!(ended.progress(), SearchProgress::Found);
    assert_eq!(denkeeper.command(32).await, Err(DenkeeperError::NotFound));
    let refused = client(&address, "forbidden-key")
        .search_episodes(&[412])
        .await;
    assert_eq!(
        refused,
        Err(DenkeeperError::Forbidden),
        "the key may not search"
    );
}

#[tokio::test]
async fn failures_are_kept_briefly_and_lookups_shared() {
    let asked = Asked::default();
    let address = fake_denkeeper(asked.clone()).await;
    let episodes = Arc::new(DenkeeperEpisodes::default());
    let episode_ids = ids(&[("sonarr", "412")]);
    let series_ids = ProviderIds::default();
    let lookup = SeriesLookup {
        key: "series-a",
        episode: &episode_ids,
        series: &series_ids,
    };
    let refused = episodes
        .season(&client(&address, "wrong-key"), lookup, 1)
        .await;
    assert_eq!(refused, Err(DenkeeperError::Unauthorized));
    let kept = episodes.season(&client(&address, KEY), lookup, 1).await;
    assert_eq!(
        kept,
        Err(DenkeeperError::Unauthorized),
        "the failure is kept: Denkeeper is not asked again at once"
    );
    assert!(!episodes.knows_series("series-a"), "nothing found yet");
    episodes.forget();

    let mut running = JoinSet::new();
    for _ in 0..5 {
        let episodes = Arc::clone(&episodes);
        let denkeeper = client(&address, KEY);
        let episode_ids = episode_ids.clone();
        running.spawn(async move {
            let lookup = SeriesLookup {
                key: "series-a",
                episode: &episode_ids,
                series: &ProviderIds::default(),
            };
            episodes.season(&denkeeper, lookup, 1).await
        });
    }
    while let Some(listed) = running.join_next().await {
        let listed = listed.expect("joins").expect("an answer");
        assert!(listed.is_some(), "series 7");
    }
    assert_eq!(
        asked.lists.load(Ordering::SeqCst),
        1,
        "one lookup, the others waited for it"
    );
    assert!(episodes.knows_series("series-a"), "found");
}

#[tokio::test]
async fn redirects_are_not_followed_with_the_key() {
    let elsewhere_asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&elsewhere_asked);
    let elsewhere = Router::new().fallback(move || {
        let counted = Arc::clone(&counted);
        async move {
            counted.fetch_add(1, Ordering::SeqCst);
            Json(json!({"appName": "Denkeeper"}))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let target = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, elsewhere).await });
    let redirecting = Router::new().fallback(move || {
        let target = format!("{target}/api/v5/system/status");
        async move { Redirect::temporary(&target) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, redirecting).await });

    let answer = client(&address, KEY).status().await;
    assert_eq!(answer, Err(DenkeeperError::Redirected));
    assert_eq!(
        elsewhere_asked.load(Ordering::SeqCst),
        0,
        "the key went nowhere else"
    );
}
