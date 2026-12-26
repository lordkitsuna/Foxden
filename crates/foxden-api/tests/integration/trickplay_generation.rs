//! P19.1c: the "Generate Trickplay Images" task makes a video's sets
//! (ADR 0062) where its library turns trickplay on, keeps them on later
//! runs, imports sheets found without a set, and clears them when the
//! library turns it off; "Migrate Trickplay Image Location" copies in the
//! sets found beside the media. Sets stay in the server's folder whatever
//! `SaveTrickplayWithMedia` says (ADR 0070). Real jellyfin-ffmpeg makes the source
//! (skipped when it is not installed); pictures come from the GPU when
//! the host has one.

use std::path::PathBuf;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::TrickplayInfo;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;
use crate::common::Fixture;

/// The listed task whose `Key` is `key`.
async fn task_with_key(f: &Fixture, key: &str) -> Value {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks: Vec<Value> = serde_json::from_str(&body).expect("JSON");
    tasks
        .into_iter()
        .find(|task| task["Key"] == key)
        .expect("the task")
}

async fn task_id(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks: Vec<Value> = serde_json::from_str(&body).expect("JSON");
    let task = tasks
        .iter()
        .find(|task| task["Key"] == "RefreshTrickplayImages")
        .expect("the trickplay task");
    assert_eq!(task["Name"], "Generate Trickplay Images", "Jellyfin's name");
    assert_eq!(task["Category"], "Library", "Jellyfin's category");
    assert_eq!(task["Triggers"][0]["Type"], "DailyTrigger", "daily");
    assert_eq!(
        task["Triggers"][0]["TimeOfDayTicks"], 108_000_000_000_i64,
        "at 3:00"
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

/// Makes the Movies library keep sets beside the media or not.
async fn set_with_media(f: &Fixture, with_media: bool) {
    let libraries = f.database.libraries();
    let mut library = libraries
        .get(f.movies.id)
        .await
        .expect("query")
        .expect("Movies");
    library.options.save_trickplay_with_media = with_media;
    libraries
        .update_options(f.movies.id, &library.options)
        .await
        .expect("saved");
}

/// Turns the Movies library's trickplay on or off.
async fn set_trickplay(f: &Fixture, enabled: bool) {
    let libraries = f.database.libraries();
    let mut library = libraries
        .get(f.movies.id)
        .await
        .expect("query")
        .expect("Movies");
    library.options.enable_trickplay_image_extraction = enabled;
    libraries
        .update_options(f.movies.id, &library.options)
        .await
        .expect("saved");
}

async fn heat_sets(f: &Fixture) -> Vec<TrickplayInfo> {
    f.database
        .trickplay()
        .of_items(&[f.heat.id])
        .await
        .expect("query")
}

fn heat_folder(f: &Fixture) -> PathBuf {
    foxden_core::trickplay_item_dir(&f.data_path.join("trickplay"), f.heat.id)
}

#[foxden_test_database::test]
async fn the_task_makes_keeps_and_clears_sets(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    // 25 s of H.264, a keyframe every 2 s.
    let source = common::make_coded_source(
        folder.path(),
        25,
        &["-c:v", "libx264", "-g", "50", "-pix_fmt", "yuv420p"],
    );
    common::store_as_heat(&f, &source).await;
    let id = task_id(&f).await;

    run_task(&f, &id).await;
    assert!(
        heat_sets(&f).await.is_empty(),
        "trickplay is off by default"
    );

    set_trickplay(&f, true).await;
    run_task(&f, &id).await;
    let sets = heat_sets(&f).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    let set = sets[0];
    assert_eq!(
        (set.width, set.height, set.tile_width, set.tile_height),
        (320, 180, 10, 10)
    );
    assert_eq!(
        set.thumbnail_count, 3,
        "25 s at 10 s, as ffmpeg's fps rounds"
    );
    assert_eq!(set.interval, 10_000);
    assert!(set.bandwidth > 0);
    let sheet = heat_folder(&f).join("320 - 10x10").join("0.jpg");
    let facts = foxden_images::ImageFacts::read(&sheet).expect("a JPEG sheet");
    assert_eq!((facts.width, facts.height), (3200, 1800), "full-size sheet");
    let heat = f.heat.id.as_uuid().simple();
    let (status, body) = common::get(
        &f,
        "admin-token",
        &format!("/Videos/{heat}/Trickplay/320/tiles.m3u8"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("RESOLUTION=320x180,LAYOUT=10x10"), "{body}");

    // Kept as they are; a folder without a set is pruned.
    let written = std::fs::metadata(&sheet)
        .expect("sheet")
        .modified()
        .expect("time");
    let stray = heat_folder(&f).join("640 - 10x10");
    std::fs::create_dir_all(&stray).expect("stray folder");
    run_task(&f, &id).await;
    let kept = std::fs::metadata(&sheet)
        .expect("sheet")
        .modified()
        .expect("time");
    assert_eq!(written, kept, "not made again");
    assert!(!stray.exists(), "a folder without a set is removed");

    set_trickplay(&f, false).await;
    run_task(&f, &id).await;
    assert!(heat_sets(&f).await.is_empty(), "cleared");
    assert!(!heat_folder(&f).exists(), "its folder removed");
}

#[foxden_test_database::test]
async fn sheets_without_a_set_are_imported(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let source = common::make_coded_source(folder.path(), 25, &["-c:v", "libx264", "-g", "50"]);
    common::store_as_heat(&f, &source).await;
    set_trickplay(&f, true).await;
    // One sheet of 10x10 thumbnails 320x180 (3200x1800), from elsewhere.
    let set_folder = heat_folder(&f).join("320 - 10x10");
    std::fs::create_dir_all(&set_folder).expect("folder");
    let sheet = image::RgbImage::new(3200, 1800);
    sheet
        .save(set_folder.join("0.jpg"))
        .expect("a sheet is written");
    let id = task_id(&f).await;
    run_task(&f, &id).await;
    let sets = heat_sets(&f).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    let set = sets[0];
    // Jellyfin's import: one thumbnail per file, the height per row.
    assert_eq!((set.width, set.height, set.thumbnail_count), (320, 180, 1));
}

/// `SaveTrickplayWithMedia` on, lock or no lock (tests never run
/// locked): sets are made in the server's folder, and a set beside the
/// media (as Jellyfin leaves it) is only read and copied, never changed.
#[foxden_test_database::test]
async fn sets_stay_in_the_servers_folder_saved_with_the_media(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let source = common::make_coded_source(folder.path(), 25, &["-c:v", "libx264", "-g", "50"]);
    common::store_as_heat(&f, &source).await;
    set_trickplay(&f, true).await;
    set_with_media(&f, true).await;
    // Jellyfin's set beside the media, stored as imported, and a file of
    // the user's there.
    let beside = source.with_extension("trickplay");
    let jellyfins = beside.join("640 - 10x10").join("0.jpg");
    std::fs::create_dir_all(jellyfins.parent().expect("a folder")).expect("folder");
    std::fs::write(&jellyfins, "Jellyfin's sheet").expect("a sheet");
    let notes = beside.join("notes.txt");
    std::fs::write(&notes, "the user's").expect("a file of the user's");
    let imported = TrickplayInfo {
        item_id: f.heat.id,
        width: 640,
        height: 360,
        tile_width: 10,
        tile_height: 10,
        thumbnail_count: 1,
        interval: 10_000,
        bandwidth: 1000,
    };
    f.database.trickplay().save(&imported).await.expect("saved");

    let task = task_with_key(&f, "MoveTrickplayImages").await;
    assert_eq!(
        task["Name"], "Migrate Trickplay Image Location",
        "Jellyfin's name"
    );
    assert_eq!(task["Category"], "Maintenance", "Jellyfin's category");
    assert_eq!(task["Triggers"], json!([]), "run by hand");
    let move_id = task["Id"].as_str().expect("id").to_owned();
    run_task(&f, &move_id).await;
    let copied = heat_folder(&f).join("640 - 10x10").join("0.jpg");
    assert_eq!(
        std::fs::read(&copied).expect("copied in"),
        b"Jellyfin's sheet",
        "copied into the server's folder"
    );

    run_task(&f, &task_id(&f).await).await;
    let in_data = heat_folder(&f).join("320 - 10x10").join("0.jpg");
    assert!(in_data.exists(), "made in the server's folder");
    assert!(
        !beside.join("320 - 10x10").exists(),
        "nothing made beside the media"
    );
    let heat = f.heat.id.as_uuid().simple();
    let request = Request::builder()
        .uri(format!("/Videos/{heat}/Trickplay/320/0.jpg"))
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::OK, "served from there");

    std::fs::write(&copied, "kept").expect("mark the copy");
    run_task(&f, &move_id).await;
    assert_eq!(
        std::fs::read(&copied).expect("the copy"),
        b"kept",
        "a set already copied is not copied again"
    );

    set_trickplay(&f, false).await;
    run_task(&f, &task_id(&f).await).await;
    assert!(heat_sets(&f).await.is_empty(), "cleared");
    assert!(!heat_folder(&f).exists(), "the server's folder removed");
    assert_eq!(
        std::fs::read(&jellyfins).expect("still there"),
        b"Jellyfin's sheet",
        "the set beside the media is untouched"
    );
    assert!(notes.exists(), "and the user's file");
}
