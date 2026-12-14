//! Remote lyrics from LRCLIB (P22d, ADR 0067), against a fake LRCLIB.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::extract::Query;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_core::AudioData;
use jf_core::FileData;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::MediaType;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use crate::common;
use crate::common::Fixture;

fn record(id: i64, synced: Option<&str>) -> Value {
    json!({
        "id": id, "trackName": "Song", "artistName": "Band", "albumName": "Album",
        "duration": 201.5, "instrumental": false,
        "plainLyrics": "First\nSecond", "syncedLyrics": synced
    })
}

/// LRCLIB with two records like "Song" by "Band" on "Album".
async fn fake_lrclib() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    let app = Router::new()
        .route(
            "/api/search",
            routing::get(|Query(query): Query<HashMap<String, String>>| async move {
                let asked = (
                    query.get("track_name").map(String::as_str),
                    query.get("artist_name").map(String::as_str),
                    query.get("album_name").map(String::as_str),
                );
                if asked != (Some("Song"), Some("Band, Guest"), Some("Album")) {
                    return Json(json!([]));
                }
                Json(json!([record(1, Some("[00:01.00]First\n[00:02.00]Second")), record(2, None)]))
            }),
        )
        .route(
            "/api/get/{id}",
            routing::get(|Path(id): Path<i64>| async move {
                let response: Response = match id {
                    1 => Json(record(1, Some("[00:01.00]First\n[00:02.00]Second"))).into_response(),
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({"message": "Failed to find specified track", "name": "TrackNotFound", "statusCode": 404})),
                    )
                        .into_response(),
                };
                response
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await });
    address
}

/// The fixture's app using the fake LRCLIB, and a track in a music
/// library (LRCLIB enabled when `enabled`).
async fn setup(pool: PgPool, enabled: bool) -> (Fixture, Item) {
    let mut f = common::fixture(pool).await;
    let address = fake_lrclib().await;
    let mut state = f.state.clone();
    state.lrclib = jf_providers::LrcLibClient::new(&address, "test").expect("client");
    f.app = jf_api::api_router(state);
    std::fs::create_dir_all(&f.data_path).expect("data folder");
    let music = common::add_library(&f, "Music", LibraryType::Music).await;
    if enabled {
        let mut library = f
            .database
            .libraries()
            .get(music.id)
            .await
            .expect("reads")
            .expect("library");
        library.options.disabled_lyric_fetchers.clear();
        f.database
            .libraries()
            .update_options(music.id, &library.options)
            .await
            .expect("saved");
    }
    let mut song = common::item(ItemKind::Audio, "/music/Song.flac", "Song", Some(&music));
    song.is_folder = false;
    song.media_type = Some(MediaType::Audio);
    song.values.artists = vec!["Band".to_owned(), "Guest".to_owned()];
    song.audio = Some(AudioData {
        album: Some("Album".to_owned()),
        ..AudioData::default()
    });
    song.file = Some(FileData::default());
    common::save_under(&f, &song, &music).await;
    (f, song)
}

async fn search(f: &Fixture, song: &Item) -> Value {
    let uri = format!("/Audio/{}/RemoteSearch/Lyrics", song.id);
    let (status, body) = common::get(f, "key-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("json")
}

#[jf_test_database::test]
async fn lrclib_is_off_until_a_library_chooses_it(pool: PgPool) {
    let (f, song) = setup(pool, false).await;
    assert_eq!(search(&f, &song).await, json!([]), "nothing asked");
    let (status, body) = common::get(
        &f,
        "admin-token",
        "/Libraries/AvailableOptions?libraryContentType=music&isNewLibrary=true",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let options: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(
        options["LyricFetchers"],
        json!([{"Name": "LrcLib Lyrics", "DefaultEnabled": false}])
    );
    let (_, body) = common::get(
        &f,
        "admin-token",
        "/Libraries/AvailableOptions?libraryContentType=movies",
    )
    .await;
    let options: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(options["LyricFetchers"], json!([]), "tracks only");
}

#[jf_test_database::test]
async fn search_preview_and_download(pool: PgPool) {
    let (f, song) = setup(pool, true).await;
    let results = search(&f, &song).await;
    let results = results.as_array().expect("a list");
    let ids: Vec<&str> = results
        .iter()
        .map(|result| result["Id"].as_str().expect("id"))
        .collect();
    let provider = ids[0].split('_').next().expect("provider id").to_owned();
    assert_eq!(
        ids,
        [
            format!("{provider}_1_synced"),
            format!("{provider}_1_plain"),
            format!("{provider}_2_plain"),
        ],
        "synced first, a record without synced lyrics once"
    );
    assert_eq!(results[0]["ProviderName"], "LrcLib Lyrics");
    assert_eq!(
        results[0]["Lyrics"]["Metadata"],
        json!({"Artist": "Band", "Album": "Album", "Title": "Song", "Length": 2_015_000_000_i64, "IsSynced": true})
    );
    assert_eq!(results[0]["Lyrics"]["Lyrics"][0]["Start"], 10_000_000);
    assert_eq!(
        results[1]["Lyrics"]["Lyrics"],
        json!([{"Text": "First"}, {"Text": "Second"}])
    );

    let (status, body) =
        common::get(&f, "key-token", &format!("/Providers/Lyrics/{}", ids[0])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(preview["Metadata"], json!({}));
    assert_eq!(preview["Lyrics"][1]["Text"], "Second");

    let download = |id: &str| format!("/Audio/{}/RemoteSearch/Lyrics/{id}", song.id);
    let (status, body) = common::send(&f, Method::POST, "key-token", &download(ids[0]), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = common::get(&f, "key-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("\"Start\":20000000"),
        "the synced lyrics saved: {body}"
    );

    for missing in [
        format!("{provider}_9_synced"),
        format!("{provider}_2_synced"),
        "abc_1_synced".to_owned(),
    ] {
        let (status, _) =
            common::send(&f, Method::POST, "key-token", &download(&missing), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        let (status, _) =
            common::get(&f, "key-token", &format!("/Providers/Lyrics/{missing}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    }
}
