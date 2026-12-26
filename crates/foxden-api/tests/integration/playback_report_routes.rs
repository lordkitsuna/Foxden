//! Playback reports (`/Sessions/Playing*`, `/PlayingItems/*`) through the
//! API router: their effect on user data.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::ItemKind;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

const MINUTE: i64 = 600_000_000;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// A 100-minute movie in Movies.
async fn long_movie(f: &Fixture) -> Item {
    let mut movie = common::item(ItemKind::Movie, "/movies/Ran.mkv", "Ran", Some(&f.movies));
    movie.is_folder = false;
    movie.run_time_ticks = Some(100 * MINUTE);
    common::save_under(f, &movie, &f.movies).await;
    movie
}

async fn stored(f: &Fixture, token: &str, item: &Item) -> Value {
    let uri = format!("/UserItems/{}/UserData", id(item));
    common::user_data(f, token, &uri, None).await
}

async fn report(f: &Fixture, token: &str, uri: &str, body: &Value) {
    let (status, text) = common::post(f, token, uri, body).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{uri}: {text}");
}

#[foxden_test_database::test]
async fn start_progress_stop(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let item_id = json!(id(&movie));
    report(
        &f,
        "admin-token",
        "/Sessions/Playing",
        &json!({"ItemId": item_id}),
    )
    .await;
    let data = stored(&f, "admin-token", &movie).await;
    assert_eq!(
        (&data["PlayCount"], &data["Played"]),
        (&json!(1), &json!(false))
    );
    assert!(data["LastPlayedDate"].is_string(), "{data}");
    let progress = json!({"ItemId": item_id, "PositionTicks": 30 * MINUTE, "IsPaused": true});
    report(&f, "admin-token", "/Sessions/Playing/Progress", &progress).await;
    let data = stored(&f, "admin-token", &movie).await;
    assert_eq!(data["PlaybackPositionTicks"], 30 * MINUTE);
    assert_eq!(data["PlayedPercentage"], 30.0);
    let early = json!({"ItemId": item_id, "PositionTicks": 2 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Progress", &early).await;
    let data = stored(&f, "admin-token", &movie).await;
    assert_eq!(data["PlaybackPositionTicks"], 0, "under the 5% minimum");
    let stopped = json!({"ItemId": item_id, "PositionTicks": 95 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    let data = stored(&f, "admin-token", &movie).await;
    assert_eq!(
        (
            &data["Played"],
            &data["PlaybackPositionTicks"],
            &data["PlayCount"]
        ),
        (&json!(true), &json!(0), &json!(1)),
        "played to the end"
    );
    let failed = json!({"ItemId": item_id, "PositionTicks": 10 * MINUTE, "Failed": true});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &failed).await;
    assert_eq!(
        stored(&f, "admin-token", &movie).await["PlaybackPositionTicks"],
        0,
        "ignored"
    );
}

#[foxden_test_database::test]
async fn obsolete_query_forms(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let start = format!(
        "/Users/{}/PlayingItems/{}?canSeek=true",
        f.users[1].simple(),
        id(&movie)
    );
    let (status, _) = common::send(&f, Method::POST, "admin-token", &start, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&f, "admin-token", &movie).await["PlayCount"],
        1,
        "the caller's data"
    );
    let progress = format!(
        "/PlayingItems/{}/Progress?positionTicks={}",
        id(&movie),
        40 * MINUTE
    );
    let (status, _) = common::send(&f, Method::POST, "admin-token", &progress, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        stored(&f, "admin-token", &movie).await["PlaybackPositionTicks"],
        40 * MINUTE
    );
    let stop = format!("/PlayingItems/{}", id(&movie));
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &stop, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let data = stored(&f, "admin-token", &movie).await;
    assert_eq!(
        (&data["Played"], &data["PlayCount"]),
        (&json!(true), &json!(2)),
        "no position: a full play"
    );
    let bad = format!("/PlayingItems/{}/Progress?positionTicks=abc", id(&movie));
    let (status, _) = common::send(&f, Method::POST, "admin-token", &bad, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[foxden_test_database::test]
async fn reports_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = json!({"ItemId": id(&f.heat)});
    report(&f, "erin-token", "/Sessions/Playing", &heat).await;
    let stored_for_erin = f
        .database
        .user_data()
        .get(f.users[1], &f.heat.user_data_key)
        .await
        .expect("reads");
    assert!(
        stored_for_erin.is_none(),
        "an item erin cannot see is not touched"
    );
    report(&f, "key-token", "/Sessions/Playing", &heat).await;
    report(&f, "admin-token", "/Sessions/Playing", &json!({})).await;
    let negative = json!({"ItemId": id(&f.heat), "PositionTicks": -1});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &negative).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) =
        common::send(&f, Method::POST, "admin-token", "/Sessions/Playing", None).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "no body");
    let (status, _) = common::send(
        &f,
        Method::POST,
        "admin-token",
        "/Sessions/Playing/Ping",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let ping = "/Sessions/Playing/Ping?playSessionId=abc";
    let (status, _) = common::send(&f, Method::POST, "admin-token", ping, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// The caller's session as `GET /Sessions` lists it.
async fn admin_session(f: &Fixture) -> Value {
    let (status, text) = common::get(f, "admin-token", "/Sessions").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let list: Value = serde_json::from_str(&text).expect("JSON");
    let sessions = list.as_array().expect("sessions");
    assert_eq!(sessions.len(), 1, "one session: {list}");
    sessions[0].clone()
}

#[foxden_test_database::test]
async fn reports_show_on_the_session(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let start = json!({
        "ItemId": id(&movie),
        "PlayMethod": "Transcode",
        "PlaySessionId": "no-such-job",
        "CanSeek": true,
        "NowPlayingQueue": [{"Id": id(&movie), "PlaylistItemId": "playlistItem0"}],
        "PlaylistItemId": "playlistItem0",
    });
    report(&f, "admin-token", "/Sessions/Playing", &start).await;
    let session = admin_session(&f).await;
    let playing = &session["NowPlayingItem"];
    assert_eq!(playing["Id"], id(&movie), "{session}");
    assert_eq!(playing["Name"], "Ran");
    assert!(playing.get("UserData").is_none(), "no user data: {playing}");
    assert!(playing.get("People").is_none(), "left out: {playing}");
    let state = &session["PlayState"];
    assert_eq!(state["PlayMethod"], "DirectPlay", "no transcoding job");
    assert_eq!(state["MediaSourceId"], id(&movie), "the item's own source");
    assert_eq!(state["CanSeek"], true);
    assert_eq!(session["PlaylistItemId"], "playlistItem0");
    assert_eq!(session["NowPlayingQueue"][0]["Id"], id(&movie));
    assert_eq!(session["NowPlayingQueueFullItems"][0]["Name"], "Ran");
    assert!(session["LastPlaybackCheckIn"].is_string(), "{session}");
    let paused = json!({"ItemId": id(&movie), "PositionTicks": 30 * MINUTE, "IsPaused": true});
    report(&f, "admin-token", "/Sessions/Playing/Progress", &paused).await;
    let session = admin_session(&f).await;
    assert_eq!(session["PlayState"]["IsPaused"], true);
    assert_eq!(session["PlayState"]["PositionTicks"], 30 * MINUTE);
    let paused_at = session["LastPausedDate"].clone();
    assert!(paused_at.is_string(), "{session}");
    report(&f, "admin-token", "/Sessions/Playing/Progress", &paused).await;
    assert_eq!(
        admin_session(&f).await["LastPausedDate"],
        paused_at,
        "kept while paused"
    );
    let stopped = json!({"ItemId": id(&movie), "PositionTicks": 31 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    let session = admin_session(&f).await;
    assert!(session.get("NowPlayingItem").is_none(), "{session}");
    assert_eq!(session["PlayState"]["CanSeek"], false, "a fresh play state");
    assert_eq!(
        session["NowPlayingQueue"][0]["Id"],
        id(&movie),
        "the queue stays"
    );
}

#[foxden_test_database::test]
async fn viewing_shows_on_the_session(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let uri = format!("/Sessions/Viewing?itemId={}", id(&movie));
    let (status, text) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let session = admin_session(&f).await;
    assert_eq!(session["NowViewingItem"]["Name"], "Ran", "{session}");
    assert!(session.get("NowPlayingItem").is_none(), "not playing");
    for (uri, expected) in [
        ("/Sessions/Viewing".to_owned(), StatusCode::BAD_REQUEST),
        (
            "/Sessions/Viewing?itemId=nope".to_owned(),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!(
                "/Sessions/Viewing?itemId={}",
                uuid::Uuid::from_u128(9).simple()
            ),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/Sessions/Viewing?itemId={}&sessionId=gone", id(&movie)),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (status, _) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
        assert_eq!(status, expected, "{uri}");
    }
}

#[foxden_test_database::test]
async fn playback_moves_on_between_reports(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let start = json!({"ItemId": id(&movie), "PositionTicks": 10 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing", &start).await;
    let check_in = admin_session(&f).await["LastPlaybackCheckIn"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(2300)).await;
    let session = admin_session(&f).await;
    let position = session["PlayState"]["PositionTicks"]
        .as_i64()
        .expect("position");
    assert!(
        position >= 10 * MINUTE + 20_000_000,
        "two seconds on: {position}"
    );
    assert_eq!(session["LastPlaybackCheckIn"], check_in, "no check-in");
    assert_eq!(
        stored(&f, "admin-token", &movie).await["PlaybackPositionTicks"],
        0,
        "no user data saved"
    );
    let paused = json!({"ItemId": id(&movie), "PositionTicks": 20 * MINUTE, "IsPaused": true});
    report(&f, "admin-token", "/Sessions/Playing/Progress", &paused).await;
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    assert_eq!(
        admin_session(&f).await["PlayState"]["PositionTicks"],
        20 * MINUTE,
        "held while paused"
    );
    let stopped = json!({"ItemId": id(&movie), "PositionTicks": 20 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    assert!(
        admin_session(&f).await.get("NowPlayingItem").is_none(),
        "stopped for good"
    );
}

#[foxden_test_database::test]
async fn a_stop_in_the_end_credits_counts_as_played(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut episode = common::item(ItemKind::Movie, "/movies/Ep.mkv", "Ep", Some(&f.movies));
    episode.is_folder = false;
    episode.run_time_ticks = Some(30 * MINUTE);
    common::save_under(&f, &episode, &f.movies).await;
    let mut media = foxden_db::ItemMedia::new(episode.id);
    for (minutes, name) in [
        (0, "Opening"),
        (2, "Part A"),
        (14, "Part B"),
        (22, "ED"),
        (29, "Preview"),
    ] {
        media.chapters.push(foxden_core::Chapter {
            start_position_ticks: minutes * MINUTE,
            name: Some(name.to_owned()),
            image: None,
        });
    }
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("chapters");
    let item_id = json!(id(&episode));
    report(
        &f,
        "admin-token",
        "/Sessions/Playing",
        &json!({"ItemId": item_id}),
    )
    .await;
    let before = json!({"ItemId": item_id, "PositionTicks": 20 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &before).await;
    let data = stored(&f, "admin-token", &episode).await;
    assert_eq!(
        (&data["Played"], &data["PlaybackPositionTicks"]),
        (&json!(false), &json!(20 * MINUTE)),
        "before the ending: a resume point"
    );
    // 76% of the run time, under MaxResumePct, but inside the ending.
    let credits = json!({"ItemId": item_id, "PositionTicks": 23 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing/Stopped", &credits).await;
    let data = stored(&f, "admin-token", &episode).await;
    assert_eq!(
        (&data["Played"], &data["PlaybackPositionTicks"]),
        (&json!(true), &json!(0)),
        "in the ending: played"
    );
}

#[foxden_test_database::test]
async fn the_queue_shows_only_items_the_user_may_see(pool: PgPool) {
    let f = common::fixture(pool).await;
    let start = json!({
        "ItemId": id(&f.bluey),
        "NowPlayingQueue": [
            {"Id": id(&f.bluey), "PlaylistItemId": "playlistItem0"},
            {"Id": id(&f.heat), "PlaylistItemId": "playlistItem1"},
            {"Id": id(&f.bluey), "PlaylistItemId": "playlistItem2"},
        ],
    });
    report(&f, "erin-token", "/Sessions/Playing", &start).await;
    let (status, text) = common::get(&f, "erin-token", "/Sessions").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let list: Value = serde_json::from_str(&text).expect("JSON");
    let session = &list[0];
    assert_eq!(
        session["NowPlayingQueue"].as_array().map(Vec::len),
        Some(3),
        "the queue as sent: {session}"
    );
    let full_items = session["NowPlayingQueueFullItems"]
        .as_array()
        .expect("the queue's items");
    let names: Vec<&str> = full_items
        .iter()
        .filter_map(|item| item["Name"].as_str())
        .collect();
    assert_eq!(
        names,
        ["Bluey"],
        "Heat is outside erin's libraries, Bluey once"
    );
}

#[foxden_test_database::test]
async fn a_paused_clock_stops_with_its_session(pool: PgPool) {
    let f = common::fixture(pool).await;
    let movie = long_movie(&f).await;
    let start = json!({"ItemId": id(&movie), "PositionTicks": 10 * MINUTE});
    report(&f, "admin-token", "/Sessions/Playing", &start).await;
    let paused = json!({"ItemId": id(&movie), "PositionTicks": 20 * MINUTE, "IsPaused": true});
    report(&f, "admin-token", "/Sessions/Playing/Progress", &paused).await;
    let session = admin_session(&f).await;
    let session_id = session["Id"].as_str().expect("session id").to_owned();
    assert!(f.state.automatic_progress.is_running(&session_id));
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Logout", &json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!f.sessions.contains(&session_id), "the session ended");
    assert!(
        !f.state.automatic_progress.is_running(&session_id),
        "its clock stopped"
    );
}
