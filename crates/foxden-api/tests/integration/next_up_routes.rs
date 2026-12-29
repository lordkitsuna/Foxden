//! `/Shows/NextUp` and `/Shows/Upcoming` through the API router.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use chrono::Duration;
use chrono::Utc;
use foxden_core::EpisodeData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_db::SeasonEpisode;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

/// An episode to add; specials may air before an episode.
struct Spec {
    season: i32,
    number: i32,
    name: &'static str,
    airs_before: Option<SeasonEpisode>,
}

const fn episode(season: i32, number: i32, name: &'static str) -> Spec {
    Spec {
        season,
        number,
        name,
        airs_before: None,
    }
}

const fn airing_before(
    season: i32,
    number: i32,
    name: &'static str,
    before_season: i32,
    before_episode: i32,
) -> Spec {
    Spec {
        season,
        number,
        name,
        airs_before: Some(SeasonEpisode {
            season: before_season,
            episode: before_episode,
        }),
    }
}

/// A series with `episodes` in season folders.
async fn add_series(f: &Fixture, library: &Item, name: &str, episodes: &[Spec]) -> Vec<Item> {
    let path = format!("/tv/{name}");
    let series = common::item(ItemKind::Series, &path, name, Some(library));
    common::save_under(f, &series, library).await;
    let mut seasons: Vec<Item> = Vec::new();
    let mut saved = Vec::new();
    for spec in episodes {
        let season_number = &spec.season;
        let number = &spec.number;
        let title = spec.name;
        let season = match seasons
            .iter()
            .find(|season| season.index_number == Some(*season_number))
        {
            Some(season) => season.clone(),
            None => {
                let path = format!("/tv/{name}/Season {season_number}");
                let mut season = common::item(ItemKind::Season, &path, &path, Some(&series));
                season.index_number = Some(*season_number);
                season.links.series_id = Some(series.id);
                common::save_under(f, &season, &series).await;
                seasons.push(season.clone());
                season
            }
        };
        let path = format!("/tv/{name}/Season {season_number}/{title}.mkv");
        let mut episode = common::item(ItemKind::Episode, &path, title, Some(&season));
        episode.is_folder = false;
        episode.media_type = Some(MediaType::Video);
        episode.parent_index_number = Some(*season_number);
        episode.index_number = Some(*number);
        episode.links.series_id = Some(series.id);
        episode.links.season_id = Some(season.id);
        episode.episode = Some(EpisodeData {
            airs_before_season: spec.airs_before.map(|before| before.season),
            airs_before_episode: spec.airs_before.map(|before| before.episode),
            ..EpisodeData::default()
        });
        common::save_under(f, &episode, &season).await;
        saved.push(episode);
    }
    saved
}

async fn play(f: &Fixture, episode: &Item, date: &str) {
    let uri = format!("/UserItems/{}/UserData", episode.id);
    let update = json!({"Played": true, "LastPlayedDate": date});
    let (status, body) = common::post(f, "admin-token", &uri, &update).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[foxden_test_database::test]
async fn next_up_follows_what_was_watched(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let andor = add_series(
        &f,
        &shows,
        "Andor",
        &[
            episode(1, 1, "A1"),
            episode(1, 2, "A2"),
            episode(1, 3, "A3"),
            airing_before(0, 1, "A Special", 1, 3),
            episode(0, 2, "Unplaced Special"),
        ],
    )
    .await;
    let severance = add_series(
        &f,
        &shows,
        "Severance",
        &[episode(1, 1, "S1"), episode(1, 2, "S2")],
    )
    .await;
    let next_up = |uri: &'static str| async {
        common::names(&common::list(&f, "admin-token", uri).await)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<String>>()
    };
    assert!(next_up("/Shows/NextUp").await.is_empty(), "nothing watched");
    play(&f, &andor[0], "2024-01-02T00:00:00Z").await;
    assert_eq!(next_up("/Shows/NextUp").await, ["A2"]);
    play(&f, &andor[1], "2024-01-02T01:00:00Z").await;
    assert_eq!(
        next_up("/Shows/NextUp").await,
        ["A Special"],
        "the special airing before A3"
    );
    play(&f, &severance[0], "2024-01-03T00:00:00Z").await;
    assert_eq!(
        next_up("/Shows/NextUp").await,
        ["S2", "A Special"],
        "most recently watched first"
    );
    let cutoff = common::list(
        &f,
        "admin-token",
        "/Shows/NextUp?nextUpDateCutoff=2024-01-03T00:00:00Z",
    )
    .await;
    assert_eq!(common::names(&cutoff), ["S2"]);
    let paged = common::list(&f, "admin-token", "/Shows/NextUp?startIndex=1&limit=1").await;
    assert_eq!(common::names(&paged), ["A Special"]);
    assert_eq!(paged["TotalRecordCount"], 2);
    let uncounted = common::list(
        &f,
        "admin-token",
        "/Shows/NextUp?enableTotalRecordCount=false",
    )
    .await;
    assert_eq!(uncounted["TotalRecordCount"], 0, "as in Jellyfin");
    let uri = format!("/UserItems/{}/UserData", andor[3].id);
    common::post(
        &f,
        "admin-token",
        &uri,
        &json!({"PlaybackPositionTicks": 10}),
    )
    .await;
    let without = common::list(&f, "admin-token", "/Shows/NextUp?enableResumable=false").await;
    assert_eq!(
        common::names(&without),
        ["S2"],
        "a started next episode is left out"
    );
    let rewatching = common::list(&f, "admin-token", "/Shows/NextUp?enableRewatching=true").await;
    assert!(
        common::names(&rewatching).contains(&"S2"),
        "unplayed ones stay"
    );
    let (status, _) = common::get(&f, "key-token", "/Shows/NextUp").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user");
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'LatestItemExcludes', $2)",
    )
    .bind(f.users[0])
    .bind(vec![shows.id.to_string()])
    .execute(f.database.pool())
    .await
    .expect("preference");
    assert!(
        next_up("/Shows/NextUp").await.is_empty(),
        "libraries excluded from latest are left out"
    );
}

#[foxden_test_database::test]
async fn rewatching_offers_the_episode_after_the_last_played(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let severance = add_series(
        &f,
        &shows,
        "Severance",
        &[episode(1, 1, "S1"), episode(1, 2, "S2")],
    )
    .await;
    play(&f, &severance[1], "2024-01-03T00:00:00Z").await;
    play(&f, &severance[0], "2024-01-04T00:00:00Z").await;
    let plain = common::list(&f, "admin-token", "/Shows/NextUp").await;
    assert!(common::names(&plain).is_empty(), "everything played");
    let again = common::list(&f, "admin-token", "/Shows/NextUp?enableRewatching=true").await;
    assert_eq!(
        common::names(&again),
        ["S2"],
        "after S1, the most recently played, comes S2"
    );
}

/// The series names of a list's items.
fn series_names(list: &serde_json::Value) -> Vec<&str> {
    list["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["SeriesName"].as_str().expect("a series name"))
        .collect()
}

#[foxden_test_database::test]
async fn a_short_page_without_a_total_looks_past_watched_series(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    // Twenty series, the eighteen most recently watched finished: the
    // two with something next are past the first batch of series.
    for number in 0..20 {
        let name = format!("Show {number:02}");
        let episodes = add_series(
            &f,
            &shows,
            &name,
            &[episode(1, 1, "E1"), episode(1, 2, "E2")],
        )
        .await;
        play(&f, &episodes[0], &format!("2024-01-02T{number:02}:00:00Z")).await;
        if number >= 2 {
            play(&f, &episodes[1], &format!("2024-01-02T{number:02}:30:00Z")).await;
        }
    }
    let counted = common::list(&f, "admin-token", "/Shows/NextUp?limit=2").await;
    assert_eq!(series_names(&counted), ["Show 01", "Show 00"]);
    assert_eq!(counted["TotalRecordCount"], 2);
    let page = "/Shows/NextUp?limit=2&enableTotalRecordCount=false";
    let uncounted = common::list(&f, "admin-token", page).await;
    assert_eq!(
        series_names(&uncounted),
        ["Show 01", "Show 00"],
        "the same page"
    );
    let page = "/Shows/NextUp?startIndex=1&limit=1&enableTotalRecordCount=false";
    let second = common::list(&f, "admin-token", page).await;
    assert_eq!(series_names(&second), ["Show 00"]);
}

#[foxden_test_database::test]
async fn next_up_for_one_series(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let andor = add_series(
        &f,
        &shows,
        "Andor",
        &[
            episode(1, 1, "A1"),
            episode(1, 2, "A2"),
            episode(0, 1, "Unplaced Special"),
        ],
    )
    .await;
    let series_id = andor[0].links.series_id.expect("a series");
    let uri = format!("/Shows/NextUp?seriesId={series_id}");
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &uri).await),
        ["A1"],
        "the first episode of an unwatched series"
    );
    play(&f, &andor[0], "2024-01-02T00:00:00Z").await;
    play(&f, &andor[1], "2024-01-02T01:00:00Z").await;
    assert!(
        common::names(&common::list(&f, "admin-token", &uri).await).is_empty(),
        "all watched"
    );
}

#[foxden_test_database::test]
async fn upcoming_from_yesterday(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let mut episodes = add_series(
        &f,
        &shows,
        "Andor",
        &[
            episode(1, 1, "Old"),
            episode(1, 2, "Soon"),
            episode(1, 3, "Later"),
        ],
    )
    .await;
    for (episode, days) in episodes.iter_mut().zip([-3, 1, 5]) {
        episode.dates.premiere_date = Some(Utc::now() + Duration::days(days));
        f.database.items().save(episode).await.expect("saves");
    }
    let upcoming = common::list(&f, "admin-token", "/Shows/Upcoming").await;
    assert_eq!(common::names(&upcoming), ["Soon", "Later"]);
    let one = common::list(&f, "admin-token", "/Shows/Upcoming?limit=1").await;
    assert_eq!(common::names(&one), ["Soon"]);
    assert_eq!(one["TotalRecordCount"], 1, "the page's length");
    let key = common::list(&f, "key-token", "/Shows/Upcoming").await;
    assert_eq!(common::names(&key), ["Soon", "Later"], "no user needed");
    let erin = common::list(&f, "erin-token", "/Shows/Upcoming").await;
    assert!(common::names(&erin).is_empty(), "not her library");
}

/// The names a list route gives the administrator.
async fn names_of(f: &Fixture, uri: &str) -> Vec<String> {
    common::names(&common::list(f, "admin-token", uri).await)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// `POST` or `DELETE` on the administrator's hidden item; the status.
async fn set_hidden(f: &Fixture, method: Method, item: &Item) -> StatusCode {
    let uri = format!(
        "/foxden/Users/{}/Items/{}/Hidden",
        f.users[0].simple(),
        item.id.as_uuid().simple()
    );
    common::send(f, method, "admin-token", &uri, None).await.0
}

#[foxden_test_database::test]
async fn dropped_series_stay_out_until_played_again(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let andor = add_series(
        &f,
        &shows,
        "Andor",
        &[episode(1, 1, "A1"), episode(1, 2, "A2")],
    )
    .await;
    let severance = add_series(
        &f,
        &shows,
        "Severance",
        &[episode(1, 1, "S1"), episode(1, 2, "S2")],
    )
    .await;
    play(&f, &andor[0], "2024-01-02T00:00:00Z").await;
    play(&f, &severance[0], "2024-01-03T00:00:00Z").await;
    let uri = format!("/UserItems/{}/UserData", andor[1].id);
    common::post(
        &f,
        "admin-token",
        &uri,
        &json!({"PlaybackPositionTicks": 10}),
    )
    .await;
    assert_eq!(names_of(&f, "/Shows/NextUp").await, ["S2", "A2"]);
    assert_eq!(names_of(&f, "/UserItems/Resume").await, ["A2"]);
    // An episode stands for its series.
    assert_eq!(
        set_hidden(&f, Method::POST, &andor[0]).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(names_of(&f, "/Shows/NextUp").await, ["S2"], "dropped");
    assert!(
        names_of(&f, "/UserItems/Resume").await.is_empty(),
        "its episodes too"
    );
    let series_id = andor[0].links.series_id.expect("series");
    let asked = format!("/Shows/NextUp?seriesId={}", series_id.as_uuid().simple());
    assert_eq!(names_of(&f, &asked).await, ["A2"], "asked for by id");
    let uri = format!("/foxden/Users/{}/Items/Hidden", f.users[0].simple());
    let (status, text) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let hidden: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(
        hidden[0]["ItemId"],
        series_id.as_uuid().simple().to_string(),
        "{hidden}"
    );
    let (status, _) = common::send(
        &f,
        Method::POST,
        "erin-token",
        &uri.replace(
            "Hidden",
            &format!("{}/Hidden", andor[0].id.as_uuid().simple()),
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "not erin's list");
    assert_eq!(
        set_hidden(&f, Method::POST, &shows).await,
        StatusCode::BAD_REQUEST,
        "a library"
    );
    // Playing an episode of it again brings it back.
    let start = json!({"ItemId": andor[1].id.as_uuid().simple().to_string()});
    let (status, text) = common::post(&f, "admin-token", "/Sessions/Playing", &start).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    assert_eq!(
        names_of(&f, "/Shows/NextUp").await,
        ["A2", "S2"],
        "back, most recently watched"
    );
    assert_eq!(
        set_hidden(&f, Method::POST, &severance[1]).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(names_of(&f, "/Shows/NextUp").await, ["A2"]);
    assert_eq!(
        set_hidden(&f, Method::DELETE, &severance[1]).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        names_of(&f, "/Shows/NextUp").await,
        ["A2", "S2"],
        "shown again"
    );
}

#[foxden_test_database::test]
async fn hidden_items_switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "HiddenResumeItems = false\n",
    )
    .expect("written");
    let config = std::sync::Arc::new(foxden_api::ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("saved");
    let state = foxden_api::AppState::new(
        config,
        f.database.clone(),
        std::sync::Arc::new(foxden_core::ServerIdentity::with_id(
            common::SERVER_ID.to_owned(),
        )),
        std::sync::Arc::new(foxden_api::ServerEnvironment::for_dir(dirs.path())),
    );
    f.app = foxden_api::api_router(state);
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let andor = add_series(
        &f,
        &shows,
        "Andor",
        &[episode(1, 1, "A1"), episode(1, 2, "A2")],
    )
    .await;
    play(&f, &andor[0], "2024-01-02T00:00:00Z").await;
    f.database
        .hidden_resume_items()
        .hide(f.users[0], andor[0].links.series_id.expect("series"))
        .await
        .expect("hidden");
    assert_eq!(
        names_of(&f, "/Shows/NextUp").await,
        ["A2"],
        "as in Jellyfin"
    );
    assert_eq!(
        set_hidden(&f, Method::POST, &andor[0]).await,
        StatusCode::NOT_FOUND
    );
}

/// Over every library (the home screen), a user's own libraries (their
/// rustpiped subscriptions, a series per channel) give at most two next
/// episodes, of the series played last; their library's own row keeps
/// them all.
#[foxden_test_database::test]
async fn own_libraries_give_the_home_next_up_two_episodes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let shows = common::add_library(&f, "Shows", LibraryType::TvShows).await;
    let feed = common::add_library(&f, "Feed", LibraryType::TvShows).await;
    let andor = add_series(
        &f,
        &shows,
        "Andor",
        &[episode(1, 1, "A1"), episode(1, 2, "A2")],
    )
    .await;
    play(&f, &andor[0], "2024-01-01T00:00:00Z").await;
    for (channel, played) in [
        ("X", "2024-02-01T00:00:00Z"),
        ("Y", "2024-03-01T00:00:00Z"),
        ("Z", "2024-04-01T00:00:00Z"),
    ] {
        let first = format!("{channel}1");
        let second = format!("{channel}2");
        let videos = [episode(1, 1, first.leak()), episode(1, 2, second.leak())];
        let saved = add_series(&f, &feed, channel, &videos).await;
        play(&f, &saved[0], played).await;
    }
    sqlx::query("UPDATE libraries SET owner_id = $1 WHERE id = $2")
        .bind(f.users[0])
        .bind(feed.id.as_uuid())
        .execute(f.database.pool())
        .await
        .expect("owned");

    let home = common::list(&f, "admin-token", "/Shows/NextUp").await;
    assert_eq!(
        common::names(&home),
        ["Z2", "Y2", "A2"],
        "the two series played last, and the rest of the libraries"
    );
    assert_eq!(home["TotalRecordCount"], 3, "{home}");
    let paged = common::list(
        &f,
        "admin-token",
        "/Shows/NextUp?limit=2&enableTotalRecordCount=false",
    )
    .await;
    assert_eq!(common::names(&paged), ["Z2", "Y2"], "paged after the cap");
    let own = common::list(
        &f,
        "admin-token",
        &format!("/Shows/NextUp?parentId={}", feed.id),
    )
    .await;
    assert_eq!(
        common::names(&own),
        ["Z2", "Y2", "X2"],
        "the library's own row keeps them all"
    );
}
