//! Remote lyrics from LRCLIB (P22d, ADR 0067), against a fake LRCLIB.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::AudioData;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaType;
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

/// The exact lookups asked of the fake LRCLIB, as `<track>|<duration>`.
type Asked = Arc<Mutex<Vec<String>>>;

/// `/api/get`: "Song" and "Plain" by "Band" on "Album" have lyrics (the
/// latter plain only), "Long" is refused, the rest are missing.
async fn exact(
    State(asked): State<Asked>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let field = |name: &str| query.get(name).cloned().unwrap_or_default();
    let track = field("track_name");
    asked
        .lock()
        .expect("lock")
        .push(format!("{track}|{}", field("duration")));
    if (field("artist_name"), field("album_name")) != ("Band".to_owned(), "Album".to_owned()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match track.as_str() {
        "Song" => Json(record(1, Some("[00:01.00]First\n[00:02.00]Second"))).into_response(),
        "Plain" => Json(record(2, None)).into_response(),
        "Long" => StatusCode::BAD_REQUEST.into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A fake LRCLIB: two records like "Song" by "Band" on "Album" for a
/// search, and `exact`.
struct Fake {
    address: String,
    asked: Asked,
}

/// LRCLIB with two records like "Song" by "Band" on "Album".
async fn fake_lrclib() -> Fake {
    let asked = Asked::default();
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
        )
        .route("/api/get", routing::get(exact))
        .with_state(asked.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Fake { address, asked }
}

struct Setup {
    f: Fixture,
    music: Item,
    song: Item,
    asked: Asked,
}

/// Lets `library` use LRCLIB.
async fn enable(f: &Fixture, library: &Item) {
    let libraries = f.database.libraries();
    let mut stored = libraries
        .get(library.id)
        .await
        .expect("reads")
        .expect("library");
    stored.options.disabled_lyric_fetchers.clear();
    libraries
        .update_options(library.id, &stored.options)
        .await
        .expect("saved");
}

/// A track by "Band" and "Guest" of 201.5 s, on `album`.
async fn add_track(f: &Fixture, library: &Item, name: &str, album: Option<&str>) -> Item {
    let path = format!("/music/{name}.flac");
    let mut track = common::item(ItemKind::Audio, &path, name, Some(library));
    track.is_folder = false;
    track.media_type = Some(MediaType::Audio);
    track.run_time_ticks = Some(2_015_000_000);
    track.values.artists = vec!["Band".to_owned(), "Guest".to_owned()];
    track.audio = Some(AudioData {
        album: album.map(str::to_owned),
        ..AudioData::default()
    });
    track.file = Some(FileData::default());
    common::save_under(f, &track, library).await;
    track
}

/// The fixture's app using the fake LRCLIB, and a track in a music
/// library (LRCLIB enabled when `enabled`).
async fn setup(pool: PgPool, enabled: bool) -> Setup {
    let mut f = common::fixture(pool).await;
    let fake = fake_lrclib().await;
    let mut state = f.state.clone();
    state.lrclib = foxden_providers::LrcLibClient::new(&fake.address, "test").expect("client");
    f.app = foxden_api::api_router(state);
    std::fs::create_dir_all(&f.data_path).expect("data folder");
    let music = common::add_library(&f, "Music", LibraryType::Music).await;
    if enabled {
        enable(&f, &music).await;
    }
    let song = add_track(&f, &music, "Song", Some("Album")).await;
    Setup {
        f,
        music,
        song,
        asked: fake.asked,
    }
}

async fn search(f: &Fixture, song: &Item) -> Value {
    let uri = format!("/Audio/{}/RemoteSearch/Lyrics", song.id);
    let (status, body) = common::get(f, "key-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("json")
}

#[foxden_test_database::test]
async fn lrclib_is_off_until_a_library_chooses_it(pool: PgPool) {
    let Setup { f, song, .. } = setup(pool, false).await;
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

#[foxden_test_database::test]
async fn search_preview_and_download(pool: PgPool) {
    let Setup { f, song, .. } = setup(pool, true).await;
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

async fn task_id(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks: Vec<Value> = serde_json::from_str(&body).expect("JSON");
    let task = tasks
        .iter()
        .find(|task| task["Key"] == "DownloadLyrics")
        .expect("the lyrics task");
    assert_eq!(task["Name"], "Download missing lyrics", "Jellyfin's name");
    assert_eq!(task["Category"], "Library", "Jellyfin's category");
    assert_eq!(
        task["Triggers"],
        json!([{"Type": "IntervalTrigger", "IntervalTicks": 864_000_000_000_i64}]),
        "daily"
    );
    task["Id"].as_str().expect("id").to_owned()
}

/// Runs the task and waits until it completed.
async fn run_task(f: &Fixture, id: &str) {
    let uri = format!("/ScheduledTasks/Running/{id}");
    let (status, body) = common::post(f, "admin-token", &uri, &json!(null)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (_, body) = common::get(f, "admin-token", &format!("/ScheduledTasks/{id}")).await;
        let task: Value = serde_json::from_str(&body).expect("JSON");
        if task["State"] == "Idle" && !task["LastExecutionResult"].is_null() {
            assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
            return;
        }
    }
    panic!("the task did not finish");
}

async fn lyrics_of(f: &Fixture, track: &Item) -> Value {
    let (status, body) = common::get(f, "key-token", &format!("/Audio/{}/Lyrics", track.id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("json")
}

fn asked(setup: &Setup) -> Vec<String> {
    let mut asked = std::mem::take(&mut *setup.asked.lock().expect("lock"));
    asked.sort();
    asked
}

#[foxden_test_database::test]
async fn the_task_downloads_missing_lyrics_once(pool: PgPool) {
    let setup = setup(pool, true).await;
    let f = &setup.f;
    let plain = add_track(f, &setup.music, "Plain", Some("Album")).await;
    add_track(f, &setup.music, "Missing", Some("Album")).await;
    add_track(f, &setup.music, "Long", Some("Album")).await;
    add_track(f, &setup.music, "Single", None).await;
    let mut deleted = add_track(f, &setup.music, "Deleted", Some("Album")).await;
    deleted.file = Some(FileData {
        hidden_sidecars: vec!["/music/Deleted.lrc".to_owned()],
        ..FileData::default()
    });
    f.database.items().save(&deleted).await.expect("saved");
    let other = common::add_library(f, "Other music", LibraryType::Music).await;
    add_track(f, &other, "Elsewhere", Some("Album")).await;

    let id = task_id(f).await;
    run_task(f, &id).await;
    assert_eq!(
        asked(&setup),
        ["Long|201.5", "Missing|201.5", "Plain|201.5", "Song|201.5"],
        "enabled libraries' tracks with all four fields, not deleted lyrics"
    );
    assert_eq!(
        lyrics_of(f, &setup.song).await["Lyrics"][1]["Start"],
        20_000_000,
        "synced first"
    );
    assert_eq!(
        lyrics_of(f, &plain).await["Lyrics"],
        json!([{"Text": "First"}, {"Text": "Second"}])
    );

    run_task(f, &id).await;
    assert_eq!(
        asked(&setup),
        Vec::<String>::new(),
        "misses wait, found lyrics stay"
    );
}
