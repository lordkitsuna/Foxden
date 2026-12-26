//! Intros and credits from a season's audio (ADR 0031, P15.2) with real
//! jellyfin-ffmpeg (skipped when it is not installed): the Media Segment
//! Scan task, keyframe snapping, `GET /MediaSegments` with chapter names
//! taking precedence, skipping analysed seasons, decoding only changed
//! episodes (kept fingerprints), and the switches.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use chrono::TimeDelta;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::Chapter;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::KeyframeData;
use foxden_core::MediaType;
use foxden_core::ServerIdentity;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use crate::common;
use crate::common::Fixture;

const SECOND: i64 = 10_000_000;
const LEADS: [u32; 3] = [5, 9, 13];

/// A series with one season of three generated episodes in Kids.
async fn add_season(f: &Fixture, folder: &std::path::Path) -> Vec<Item> {
    let series = common::item(ItemKind::Series, "/kids/Chime", "Chime", Some(&f.kids));
    common::save_under(f, &series, &f.kids).await;
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Chime/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    common::save_under(f, &season, &series).await;
    let mut episodes = Vec::new();
    for (number, lead) in (1..).zip(LEADS) {
        let file = common::make_episode_audio(folder, number, lead);
        let path = file.to_str().expect("UTF-8 path");
        let mut episode = common::item(
            ItemKind::Episode,
            path,
            &format!("E{number}"),
            Some(&season),
        );
        episode.is_folder = false;
        episode.media_type = Some(MediaType::Video);
        episode.links.series_id = Some(series.id);
        episode.links.season_id = Some(season.id);
        episode.index_number = Some(i32::try_from(number).expect("small"));
        episode.run_time_ticks = Some(i64::from(lead + 225) * SECOND);
        common::save_under(f, &episode, &season).await;
        episodes.push(episode);
    }
    episodes
}

async fn task_id(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks: Vec<Value> = serde_json::from_str(&body).expect("JSON");
    let task = tasks
        .iter()
        .find(|task| task["Key"] == "TaskExtractMediaSegments")
        .expect("the Media Segment Scan task");
    assert_eq!(task["Name"], "Media Segment Scan", "Jellyfin's name");
    assert_eq!(task["Category"], "Library", "Jellyfin's category");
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

/// (type, start, end) of an item's segments, in ticks.
async fn segments(f: &Fixture, item: &Item) -> Vec<(String, i64, i64)> {
    let uri = format!("/MediaSegments/{}", item.id.as_uuid().simple());
    let (status, body) = common::get(f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result: Value = serde_json::from_str(&body).expect("JSON");
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|segment| {
            (
                segment["Type"].as_str().expect("type").to_owned(),
                segment["StartTicks"].as_i64().expect("start"),
                segment["EndTicks"].as_i64().expect("end"),
            )
        })
        .collect()
}

fn near(ticks: i64, seconds: u32) -> bool {
    (ticks - i64::from(seconds) * SECOND).abs() < SECOND
}

#[foxden_test_database::test]
async fn a_season_gets_its_intros_and_credits(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let episodes = add_season(&f, folder.path()).await;
    // A keyframe 0.8 s after the first opening starts: the intro moves there.
    let keyframes = ItemKeyframes {
        item: episodes[0].id,
        keyframes: KeyframeData::new(
            230 * SECOND,
            vec![0, 58 * SECOND / 10, 30 * SECOND, 80 * SECOND],
        ),
    };
    f.database
        .items()
        .save_keyframes(&[&keyframes])
        .await
        .expect("keyframes");
    let id = task_id(&f).await;
    run_task(&f, &id).await;
    for (episode, lead) in episodes.iter().zip(LEADS) {
        let found = segments(&f, episode).await;
        assert_eq!(found.len(), 2, "{found:?}");
        let (intro, outro) = (&found[0], &found[1]);
        assert_eq!(intro.0, "Intro");
        assert!(
            near(intro.1, lead) && near(intro.2, lead + 40),
            "intro {intro:?}, lead {lead}"
        );
        assert_eq!(outro.0, "Outro");
        assert!(
            near(outro.1, lead + 190) && near(outro.2, lead + 220),
            "outro {outro:?}, lead {lead}"
        );
    }
    assert_eq!(
        segments(&f, &episodes[0]).await[0].1,
        58 * SECOND / 10,
        "snapped to the keyframe"
    );

    // Chapter names win for the types they give.
    let media = ItemMedia {
        chapters: vec![
            Chapter {
                start_position_ticks: 0,
                name: Some("Prologue".to_owned()),
                image: None,
            },
            Chapter {
                start_position_ticks: 10 * SECOND,
                name: Some("Opening".to_owned()),
                image: None,
            },
            Chapter {
                start_position_ticks: 50 * SECOND,
                name: Some("Part A".to_owned()),
                image: None,
            },
        ],
        ..ItemMedia::new(episodes[1].id)
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    let found = segments(&f, &episodes[1]).await;
    assert_eq!(
        found[0],
        ("Intro".to_owned(), 10 * SECOND, 50 * SECOND),
        "from chapters"
    );
    assert_eq!(found.len(), 2, "and the audio outro: {found:?}");
    assert_eq!(found[1].0, "Outro");

    // An analysed season is left alone: with the files gone, a rerun keeps
    // the segments. A changed episode makes the season analysed again,
    // but only that episode is decoded: the others' fingerprints are kept,
    // so they still match each other without their files.
    drop(folder);
    run_task(&f, &id).await;
    assert_eq!(
        segments(&f, &episodes[2]).await.len(),
        2,
        "not analysed again"
    );
    let mut changed = episodes[2].clone();
    changed.dates.date_modified += TimeDelta::seconds(5);
    f.database.items().save(&changed).await.expect("saves");
    run_task(&f, &id).await;
    assert!(
        segments(&f, &episodes[2]).await.is_empty(),
        "the changed episode decoded again, its audio gone"
    );
    let first = segments(&f, &episodes[0]).await;
    assert_eq!(first.len(), 2, "unchanged episodes not decoded: {first:?}");
    assert!(
        first[0].0 == "Intro" && near(first[0].1, LEADS[0]),
        "the intro from the kept fingerprints: {first:?}"
    );
}

#[foxden_test_database::test]
async fn switches_and_disabled_providers(pool: PgPool) {
    let Some(mut f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let episodes = add_season(&f, folder.path()).await;
    let id = task_id(&f).await;
    run_task(&f, &id).await;
    assert_eq!(segments(&f, &episodes[0]).await.len(), 2);

    let provider = foxden_core::md5_guid("audio fingerprint")
        .simple()
        .to_string();
    let mut library = f
        .database
        .libraries()
        .get(f.kids.id)
        .await
        .expect("reads")
        .expect("library");
    library.options.disabled_media_segment_providers = vec![provider];
    f.database
        .libraries()
        .update_options(library.id, &library.options)
        .await
        .expect("saves");
    assert!(
        segments(&f, &episodes[0]).await.is_empty(),
        "the library disables the provider"
    );
    library.options.disabled_media_segment_providers = Vec::new();
    f.database
        .libraries()
        .update_options(library.id, &library.options)
        .await
        .expect("saves");

    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "AudioSegments = false\n",
    )
    .expect("written");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("saved");
    let state = AppState::new(
        config,
        f.database.clone(),
        Arc::new(ServerIdentity::with_id(common::SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    f.app = foxden_api::api_router(state);
    assert!(
        segments(&f, &episodes[0]).await.is_empty(),
        "the extension is off"
    );
}
