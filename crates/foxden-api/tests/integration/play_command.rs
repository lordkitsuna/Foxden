//! `POST /Sessions/{sessionId}/Playing` through the API router: the `Play`
//! message a session's socket (a channel standing in) receives.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_api::Outgoing;
use foxden_api::SocketOwner;
use foxden_core::Item;
use foxden_core::ItemKind;
use serde_json::Value;
use sqlx::PgPool;
use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// The administrator's session, with a stand-in socket attached.
async fn admin_session(f: &Fixture) -> (String, Receiver<Outgoing>) {
    let (status, text) = common::send(
        f,
        Method::POST,
        "admin-token",
        "/Sessions/Capabilities",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (status, text) = common::get(f, "admin-token", "/Sessions").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let list: Value = serde_json::from_str(&text).expect("JSON");
    let session = list[0]["Id"].as_str().expect("session id").to_owned();
    let (outgoing, received) = mpsc::channel(64);
    f.session_sockets
        .attach(&f.sessions, &session, SocketOwner::default(), outgoing)
        .expect("the session exists");
    (session, received)
}

/// Sends a play command; the `Play` message's data.
async fn play(f: &Fixture, received: &mut Receiver<Outgoing>, session: &str, query: &str) -> Value {
    let uri = format!("/Sessions/{session}/Playing?{query}");
    let (status, text) = common::send(f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{uri}: {text}");
    let Ok(Outgoing::Text(text)) = received.try_recv() else {
        panic!("a message for {uri}");
    };
    let message: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(message["MessageType"], "Play", "{message}");
    message["Data"].clone()
}

/// Season 1 of the show, holding both episodes (numbered 1 and 2).
async fn add_season(f: &Fixture, series: &Item, episodes: &[Item]) {
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Bluey Show/Season 1",
        "Season 1",
        Some(series),
    );
    season.index_number = Some(1);
    season.links.series_id = Some(series.id);
    common::save_under(f, &season, series).await;
    for (number, episode) in (1..).zip(episodes) {
        let mut episode = episode.clone();
        episode.index_number = Some(number);
        episode.parent_index_number = Some(1);
        episode.links.season_id = Some(season.id);
        f.database.items().save(&episode).await.expect("episode");
    }
}

fn ids(data: &Value) -> Vec<&str> {
    data["ItemIds"]
        .as_array()
        .expect("ids")
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

#[foxden_test_database::test]
async fn play_commands_expand_their_items(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let (series, episodes) = common::add_show(&f).await;
    add_season(&f, &series, &episodes).await;
    let (session, mut received) = admin_session(&f).await;
    let folder = play(
        &f,
        &mut received,
        &session,
        &format!("playCommand=PlayNow&itemIds={}", id(&f.movies)),
    )
    .await;
    assert_eq!(ids(&folder), [id(&f.alien), id(&f.heat)], "by sort name");
    assert_eq!(folder["PlayCommand"], "PlayNow");
    assert_eq!(folder["ControllingUserId"], f.users[0].simple().to_string());
    let query = format!(
        "playCommand=PlayNext&itemIds={},nope,{}&startPositionTicks=5",
        id(&f.heat),
        id(&f.bluey)
    );
    let listed = play(&f, &mut received, &session, &query).await;
    assert_eq!(
        ids(&listed),
        [id(&f.heat), id(&f.bluey)],
        "bad ids drop out"
    );
    assert_eq!(listed["StartPositionTicks"], 5);
    // Off for new users here (Jellyfin: on).
    sqlx::query("UPDATE users SET enable_next_episode_auto_play = true WHERE id = $1")
        .bind(f.users[0])
        .execute(&pool)
        .await
        .expect("setting");
    let first = play(
        &f,
        &mut received,
        &session,
        &format!("playCommand=PlayNow&itemIds={}", id(&episodes[0])),
    )
    .await;
    assert_eq!(
        ids(&first),
        [id(&episodes[0]), id(&episodes[1])],
        "the episodes from it on"
    );
    let last = play(
        &f,
        &mut received,
        &session,
        &format!("playCommand=PlayNow&itemIds={}", id(&episodes[1])),
    )
    .await;
    assert_eq!(ids(&last), [id(&episodes[1])]);
    let shuffled = play(
        &f,
        &mut received,
        &session,
        &format!("playCommand=PlayShuffle&itemIds={}", id(&f.movies)),
    )
    .await;
    assert_eq!(shuffled["PlayCommand"], "PlayNow", "shuffled, then played");
    let mut shuffled_ids = ids(&shuffled);
    shuffled_ids.sort_unstable();
    let mut expected = [id(&f.alien), id(&f.heat)];
    expected.sort_unstable();
    assert_eq!(shuffled_ids, expected);
    sqlx::query("UPDATE users SET enable_next_episode_auto_play = false WHERE id = $1")
        .bind(f.users[0])
        .execute(&pool)
        .await
        .expect("setting");
    let single = play(
        &f,
        &mut received,
        &session,
        &format!("playCommand=PlayNow&itemIds={}", id(&episodes[0])),
    )
    .await;
    assert_eq!(ids(&single), [id(&episodes[0])], "no autoplay");
}

#[foxden_test_database::test]
async fn play_commands_are_checked(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let (session, mut received) = admin_session(&f).await;
    for (uri, expected) in [
        (
            format!(
                "/Sessions/gone/Playing?playCommand=PlayNow&itemIds={}",
                id(&f.heat)
            ),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/Sessions/{session}/Playing?itemIds={}", id(&f.heat)),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!(
                "/Sessions/{session}/Playing?playCommand=Sing&itemIds={}",
                id(&f.heat)
            ),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, _) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
        assert_eq!(status, expected, "{uri}");
    }
    sqlx::query("UPDATE users SET enable_media_playback = false WHERE id = $1")
        .bind(f.users[0])
        .execute(&pool)
        .await
        .expect("permission");
    let uri = format!(
        "/Sessions/{session}/Playing?playCommand=PlayNow&itemIds={}",
        id(&f.heat)
    );
    let (status, _) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "may not play media");
    let nothing = play(&f, &mut received, &session, "playCommand=PlayNow&itemIds=").await;
    assert!(ids(&nothing).is_empty(), "nothing to play is no error");
}

/// A socket that stops reading is cut off once its queue is full: what
/// was queued still arrives, then the queue ends (audit, 2026-12-22).
#[foxden_test_database::test]
async fn a_socket_that_stops_reading_is_cut_off(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (session, mut received) = admin_session(&f).await;
    for _ in 0..64 {
        assert!(f.session_sockets.send(&session, "{}".to_owned()));
    }
    assert!(!f.session_sockets.send(&session, "{}".to_owned()), "full");
    assert!(
        !f.session_sockets.send(&session, "{}".to_owned()),
        "cut off"
    );
    let mut queued = 0;
    while let Some(message) = received.recv().await {
        assert_eq!(message, Outgoing::Text("{}".to_owned()));
        queued += 1;
    }
    assert_eq!(queued, 64);
}
