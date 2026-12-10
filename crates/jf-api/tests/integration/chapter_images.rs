//! P19.1d2: "Extract Chapter Images" takes a picture per chapter where the
//! library extracts them, keeps them on later runs, and drops them when
//! the library stops. Real jellyfin-ffmpeg makes the source (skipped when
//! it is not installed); pictures come from the GPU when the host has one.

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use jf_core::Chapter;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;
use crate::common::Fixture;

const SECOND: i64 = 10_000_000;

/// The chapter task's id, checking what Jellyfin lists for it.
async fn task_id(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks: Vec<Value> = serde_json::from_str(&body).expect("JSON");
    let task = tasks
        .iter()
        .find(|task| task["Key"] == "RefreshChapterImages")
        .expect("the chapter task");
    assert_eq!(task["Name"], "Extract Chapter Images", "Jellyfin's name");
    assert_eq!(task["Category"], "Library", "Jellyfin's category");
    let trigger = &task["Triggers"][0];
    assert_eq!(trigger["Type"], "DailyTrigger", "daily");
    assert_eq!(trigger["TimeOfDayTicks"], 2 * 3600 * SECOND, "at 2:00");
    assert_eq!(trigger["MaxRuntimeTicks"], 4 * 3600 * SECOND, "four hours");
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

/// Turns the Movies library's chapter pictures on or off.
async fn set_extraction(f: &Fixture, enabled: bool) {
    let libraries = f.database.libraries();
    let mut library = libraries
        .get(f.movies.id)
        .await
        .expect("query")
        .expect("Movies");
    library.options.enable_chapter_image_extraction = enabled;
    libraries
        .update_options(f.movies.id, &library.options)
        .await
        .expect("saved");
}

/// Heat's chapters as its DTO lists them.
async fn chapters(f: &Fixture) -> Vec<Value> {
    let (status, body) = common::get(f, "admin-token", &format!("/Items/{}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let dto: Value = serde_json::from_str(&body).expect("JSON");
    dto["Chapters"].as_array().expect("chapters").clone()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn the_task_takes_keeps_and_drops_pictures(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let source = common::make_coded_source(
        folder.path(),
        25,
        &["-c:v", "libx264", "-g", "50", "-pix_fmt", "yuv420p"],
    );
    common::store_as_heat(&f, &source).await;
    let items = f.database.items();
    let mut media = items
        .media_of(&[f.heat.id])
        .await
        .expect("reads")
        .remove(&f.heat.id)
        .expect("media");
    // A sidecar subtitle: the stored numbering counts it first.
    for stream in &mut media.streams {
        stream.index += 1;
    }
    let mut sidecar = MediaStream::new(0, MediaStreamType::Subtitle);
    sidecar.is_external = true;
    sidecar.path = Some(
        source
            .with_extension("en.srt")
            .to_string_lossy()
            .into_owned(),
    );
    media.streams.insert(0, sidecar);
    for start in [0, 10 * SECOND, 20 * SECOND] {
        media.chapters.push(Chapter {
            start_position_ticks: start,
            ..Chapter::default()
        });
    }
    items.save_media(&[&media]).await.expect("chapters");
    let id = task_id(&f).await;

    run_task(&f, &id).await;
    assert!(
        chapters(&f)
            .await
            .iter()
            .all(|chapter| chapter["ImageTag"].is_null()),
        "extraction is off by default"
    );

    set_extraction(&f, true).await;
    run_task(&f, &id).await;
    let listed = chapters(&f).await;
    let mut paths = Vec::new();
    for (index, chapter) in listed.iter().enumerate() {
        let path = chapter["ImagePath"].as_str().expect("a picture").to_owned();
        assert!(chapter["ImageTag"].is_string(), "tagged");
        let start = index as i64 * 10 * SECOND;
        assert!(
            path.ends_with(&format!("_{start}.jpg")),
            "Jellyfin's name: {path}"
        );
        assert!(path.contains("/metadata/library/"), "{path}");
        jf_images::ImageFacts::read(std::path::Path::new(&path)).expect("a JPEG");
        let uri = format!(
            "/Items/{}/Images/Chapter/{index}?format=jpg&maxWidth=40",
            f.heat.id
        );
        let request = Request::builder()
            .uri(uri)
            .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
            .body(Body::empty())
            .expect("request");
        let response = f.app.clone().oneshot(request).await.expect("infallible");
        assert_eq!(response.status(), StatusCode::OK, "served");
        paths.push(path);
    }

    let written = std::fs::metadata(&paths[0])
        .expect("picture")
        .modified()
        .expect("time");
    run_task(&f, &id).await;
    let kept = std::fs::metadata(&paths[0])
        .expect("picture")
        .modified()
        .expect("time");
    assert_eq!(written, kept, "not taken again");

    set_extraction(&f, false).await;
    run_task(&f, &id).await;
    assert!(
        chapters(&f)
            .await
            .iter()
            .all(|chapter| chapter["ImagePath"].is_null()),
        "links dropped"
    );
    assert!(
        paths
            .iter()
            .all(|path| !std::path::Path::new(path).exists()),
        "and the pictures deleted"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_failed_video_is_recorded_and_skipped(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let source = common::make_coded_source(folder.path(), 25, &["-c:v", "libx264", "-g", "50"]);
    common::store_as_heat(&f, &source).await;
    let items = f.database.items();
    let mut media = items
        .media_of(&[f.heat.id])
        .await
        .expect("reads")
        .remove(&f.heat.id)
        .expect("media");
    for start in [0, 10 * SECOND] {
        media.chapters.push(Chapter {
            start_position_ticks: start,
            ..Chapter::default()
        });
    }
    items.save_media(&[&media]).await.expect("chapters");
    set_extraction(&f, true).await;
    // The file breaks after it was scanned.
    std::fs::write(&source, "not a video any more").expect("overwritten");
    let id = task_id(&f).await;
    run_task(&f, &id).await;

    let heat = items.get(f.heat.id).await.expect("reads").expect("Heat");
    let ticks = jf_core::dotnet_date::ticks(heat.dates.date_modified);
    let failures = f
        .data_path
        .parent()
        .expect("the program data folder")
        .join("cache")
        .join("chapter-failures.txt");
    let recorded = std::fs::read_to_string(&failures).expect("recorded");
    assert_eq!(
        recorded,
        format!("{}{ticks}", source.display()),
        "Jellyfin's key"
    );
    run_task(&f, &id).await;
    assert_eq!(
        std::fs::read_to_string(&failures).expect("recorded"),
        recorded,
        "skipped, not recorded twice"
    );
    assert!(
        chapters(&f)
            .await
            .iter()
            .all(|chapter| chapter["ImagePath"].is_null()),
        "no pictures"
    );
}
