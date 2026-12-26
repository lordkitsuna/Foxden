//! `/Shows/{seriesId}/Seasons` and `/Shows/{seriesId}/Episodes` through
//! the API router.

use crate::common;

use axum::http::StatusCode;
use foxden_core::EpisodeData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use common::Fixture;

/// "Andor" in a TV library: Specials (a special airing before S1E2),
/// Season 1 (E1, E2), Season 2 (E1).
struct Show {
    series: Item,
    specials: Item,
    season1: Item,
    episodes: Vec<Item>,
}

/// Specials, Season 1 and Season 2 with folders, and a missing Season 3.
async fn add_seasons(f: &Fixture, series: &Item) -> Vec<Item> {
    let mut seasons = Vec::new();
    for (folder, name, number) in [
        ("Specials", "Specials", 0),
        ("Season 01", "Season 1", 1),
        ("Season 02", "Season 2", 2),
    ] {
        let path = format!("/tv/Andor/{folder}");
        let mut season = common::item(ItemKind::Season, &path, name, Some(series));
        season.index_number = Some(number);
        season.names.sort_name = format!("{number:04}");
        season.links.series_id = Some(series.id);
        common::save_under(f, &season, series).await;
        seasons.push(season);
    }
    // A season known only from metadata (no folder).
    let mut missing = common::item(
        ItemKind::Season,
        "/tv/Andor/Season 3",
        "Season 3",
        Some(series),
    );
    missing.path = None;
    missing.is_virtual = true;
    missing.index_number = Some(3);
    missing.names.sort_name = "0003".to_owned();
    missing.links.series_id = Some(series.id);
    common::save_under(f, &missing, series).await;
    seasons
}

async fn show(f: &Fixture) -> Show {
    let shows = common::add_library(f, "Shows", LibraryType::TvShows).await;
    let series = common::item(ItemKind::Series, "/tv/Andor", "Andor", Some(&shows));
    common::save_under(f, &series, &shows).await;
    let seasons = add_seasons(f, &series).await;
    let mut episodes = Vec::new();
    for (season, file, name, number, airs) in [
        (&seasons[1], "S01E01", "S1E1", 1, None),
        (&seasons[1], "S01E02", "S1E2", 2, None),
        (&seasons[2], "S02E01", "S2E1", 1, None),
        (
            &seasons[0],
            "S00E01",
            "Special",
            1,
            Some(EpisodeData {
                airs_before_season: Some(1),
                airs_before_episode: Some(2),
                ..EpisodeData::default()
            }),
        ),
    ] {
        let path = format!("{}/{file}.mkv", season.path.as_deref().expect("a path"));
        let mut episode = common::item(ItemKind::Episode, &path, name, Some(season));
        episode.is_folder = false;
        episode.media_type = Some(MediaType::Video);
        episode.parent_index_number = season.index_number;
        episode.index_number = Some(number);
        episode.names.sort_name = file.to_lowercase();
        episode.links.series_id = Some(series.id);
        episode.links.season_id = Some(season.id);
        episode.episode = airs;
        common::save_under(f, &episode, season).await;
        episodes.push(episode);
    }
    let [specials, season1, _] = <[Item; 3]>::try_from(seasons).expect("three seasons");
    Show {
        series,
        specials,
        season1,
        episodes,
    }
}

#[foxden_test_database::test]
async fn seasons_by_sort_name(pool: PgPool) {
    let f = common::fixture(pool).await;
    let show = show(&f).await;
    let uri = format!("/Shows/{}/Seasons", show.series.id);
    let all = common::list(&f, "admin-token", &uri).await;
    assert_eq!(common::names(&all), ["Specials", "Season 1", "Season 2"]);
    assert_eq!(all["TotalRecordCount"], 3);
    assert_eq!(all["Items"][1]["SeriesName"], "Andor");
    let specials = common::list(&f, "admin-token", &format!("{uri}?isSpecialSeason=true")).await;
    assert_eq!(common::names(&specials), ["Specials"]);
    let regular = common::list(&f, "admin-token", &format!("{uri}?isSpecialSeason=false")).await;
    assert_eq!(common::names(&regular), ["Season 1", "Season 2"]);
    let (status, _) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not her library");
    let (status, _) =
        common::get(&f, "admin-token", &format!("/Shows/{}/Seasons", f.heat.id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not a series");
    let missing = common::list(&f, "admin-token", &format!("{uri}?isMissing=true")).await;
    assert_eq!(
        common::names(&missing),
        ["Specials", "Season 1", "Season 2"],
        "a user who does not display missing seasons never gets them"
    );
    let key = common::list(&f, "key-token", &uri).await;
    assert_eq!(
        common::names(&key),
        ["Specials", "Season 1", "Season 2", "Season 3"],
        "an API key sees missing seasons too"
    );
}

#[foxden_test_database::test]
async fn episodes_in_aired_order(pool: PgPool) {
    let f = common::fixture(pool).await;
    let show = show(&f).await;
    let uri = format!("/Shows/{}/Episodes", show.series.id);
    let all = common::list(&f, "admin-token", &uri).await;
    assert_eq!(
        common::names(&all),
        ["S1E1", "Special", "S1E2", "S2E1"],
        "the special once, where it airs"
    );
    assert_eq!(all["TotalRecordCount"], 4);
    let season1 = common::list(
        &f,
        "admin-token",
        &format!("{uri}?seasonId={}", show.season1.id),
    )
    .await;
    assert_eq!(common::names(&season1), ["S1E1", "Special", "S1E2"]);
    let specials = common::list(&f, "admin-token", &format!("{uri}?season=0")).await;
    assert_eq!(common::names(&specials), ["Special"]);
    let by_number = common::list(&f, "admin-token", &format!("{uri}?season=1")).await;
    assert_eq!(common::names(&by_number), common::names(&season1));
    let none = common::list(&f, "admin-token", &format!("{uri}?season=7")).await;
    assert!(common::names(&none).is_empty(), "no such season");
    let start = format!("{uri}?startItemId={}", show.episodes[1].id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &start).await),
        ["S1E2", "S2E1"]
    );
    let page = common::list(&f, "admin-token", &format!("{uri}?startIndex=1&limit=2")).await;
    assert_eq!(common::names(&page), ["Special", "S1E2"]);
    assert_eq!(
        (page["StartIndex"].clone(), page["TotalRecordCount"].clone()),
        (Value::from(1), Value::from(4))
    );
    let adjacent = format!("{uri}?adjacentTo={}", show.episodes[3].id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &adjacent).await),
        ["S1E1", "Special", "S1E2"]
    );
    let missing = common::list(&f, "admin-token", &format!("{uri}?isMissing=true")).await;
    assert!(common::names(&missing).is_empty(), "nothing missing");
    let random = common::list(&f, "admin-token", &format!("{uri}?sortBy=Random")).await;
    let mut shuffled = common::names(&random);
    shuffled.sort_unstable();
    assert_eq!(shuffled, ["S1E1", "S1E2", "S2E1", "Special"], "all of them");
    let specials_season = format!("{uri}?seasonId={}", show.specials.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &specials_season).await),
        ["Special"]
    );
}

#[foxden_test_database::test]
async fn episode_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let show = show(&f).await;
    let unknown = Uuid::new_v4();
    let uri = format!("/Shows/{}/Episodes?seasonId={unknown}", show.series.id);
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, format!("\"No season exists with Id {unknown}\""));
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Shows/{unknown}/Episodes")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, "\"Series not found\"");
    let theirs = format!("/Shows/{}/Episodes", show.series.id);
    assert!(
        common::names(&common::list(&f, "erin-token", &theirs).await).is_empty(),
        "her restrictions apply"
    );
}

/// A season's episodes come with the lists asked for (chosen from the
/// series' episodes read without them), in the season's order.
#[foxden_test_database::test]
async fn a_seasons_episodes_carry_their_people(pool: PgPool) {
    use foxden_core::ItemPerson;
    use foxden_core::PersonKind;

    let f = common::fixture(pool).await;
    let show = show(&f).await;
    let items = f.database.items();
    for episode in &show.episodes {
        let mut credited = items.get(episode.id).await.expect("reads").expect("stored");
        credited.people = vec![ItemPerson {
            id: foxden_core::ItemId::from_uuid(Uuid::new_v4()),
            name: format!("Director of {}", episode.names.name),
            kind: PersonKind::Director,
            role: None,
            sort_order: None,
            image_url: None,
        }];
        items.save(&credited).await.expect("saves");
    }
    let uri = format!(
        "/Shows/{}/Episodes?seasonId={}&Fields=People",
        show.series.id, show.season1.id
    );
    let season = common::list(&f, "admin-token", &uri).await;
    assert_eq!(common::names(&season), ["S1E1", "Special", "S1E2"]);
    let directors: Vec<&str> = season["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|episode| episode["People"][0]["Name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        directors,
        [
            "Director of S1E1",
            "Director of Special",
            "Director of S1E2"
        ]
    );
}

/// How long the series page's credits request takes for a long series:
/// 1,000 episodes of 15 credits each (from 300 people). Ignored by
/// default; run with `cargo test -p foxden-api --test integration
/// tv_shows_routes::timing -- --ignored --nocapture`.
#[foxden_test_database::test]
#[ignore = "a timing, not a check"]
async fn timing_of_a_long_series_credits(pool: PgPool) {
    use foxden_core::ItemPerson;
    use foxden_core::PathCase;
    use foxden_core::PersonKind;

    let f = common::fixture(pool).await;
    let show = show(&f).await;
    let (series, season) = (&show.series, &show.season1);
    let items = f.database.items();
    let mut ancestors = vec![season.id];
    ancestors.extend(items.ancestors(season.id).await.expect("ancestors"));
    let mut episodes = Vec::new();
    for number in 0..1000 {
        let path = format!("/tv/Andor/Season 1/Long {number}.mkv");
        let mut episode = common::item(ItemKind::Episode, &path, &path, Some(season));
        episode.is_folder = false;
        episode.media_type = Some(MediaType::Video);
        episode.parent_index_number = Some(1);
        episode.index_number = Some(number);
        episode.links.series_id = Some(series.id);
        episode.links.season_id = Some(season.id);
        for slot in 0..15 {
            let name = format!("Person {}", (number * 7 + slot) % 300);
            let kind = match slot {
                0 => PersonKind::Director,
                1 | 2 => PersonKind::Writer,
                _ => PersonKind::Actor,
            };
            episode.people.push(ItemPerson {
                id: foxden_core::person_id(
                    &name,
                    std::path::Path::new("/data"),
                    PathCase::Sensitive,
                ),
                name,
                kind,
                role: Some(format!("Role {slot}")),
                sort_order: None,
                image_url: None,
            });
        }
        episodes.push(episode);
    }
    for chunk in episodes.chunks(250) {
        items.save_many(chunk).await.expect("episodes");
        for episode in chunk {
            items
                .set_ancestors(episode.id, &ancestors)
                .await
                .expect("ancestors");
        }
    }
    let uri = format!(
        "/Shows/{}/Episodes?Fields=People&EnableImages=false&EnableUserData=false",
        series.id
    );
    for run in ["first", "again"] {
        let started = std::time::Instant::now();
        let (status, body) = common::get(&f, "admin-token", &uri).await;
        assert_eq!(status, StatusCode::OK);
        println!("{run}: {:?}, {} bytes", started.elapsed(), body.len());
        assert!(body.len() > 100_000, "the episodes: {body:.200}");
    }
}
