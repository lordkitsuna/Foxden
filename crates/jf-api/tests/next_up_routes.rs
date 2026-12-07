//! `/Shows/NextUp` and `/Shows/Upcoming` through the API router.

mod common;

use axum::http::StatusCode;
use chrono::Duration;
use chrono::Utc;
use jf_core::EpisodeData;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_db::SeasonEpisode;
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
