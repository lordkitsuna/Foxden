//! Progressive streams through ffmpeg end to end: whole files in several
//! containers, a client that stops early, and a stopped playback (real
//! jellyfin-ffmpeg; skipped when it is not installed).

mod common;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use axum::body;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use common::Fixture;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

async fn open(f: &Fixture, method: Method, uri: &str) -> Response {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    f.app.clone().oneshot(request).await.expect("infallible")
}

async fn fetch(f: &Fixture, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = open(f, Method::GET, uri).await;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, bytes.to_vec())
}

fn probe(bytes: &[u8], folder: &Path, name: &str) -> String {
    let path = folder.join(name);
    std::fs::write(&path, bytes).expect("write");
    let ffprobe = common::real_ffmpeg().expect("ffmpeg").ffprobe;
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,channels",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .expect("ffprobe runs");
    let mut lines: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if !line.is_empty() && !lines.iter().any(|seen| seen == line) {
            lines.push(line.to_owned());
        }
    }
    lines.join(" ")
}

fn video_query(f: &Fixture, session: &str) -> String {
    let source = f.heat.id.as_uuid().simple();
    format!(
        "MediaSourceId={source}&DeviceId=d&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&VideoBitrate=1500000&MaxAudioChannels=2"
    )
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn whole_transcodes(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 8)).await;
    let id = f.heat.id;
    for (container, content_type) in [
        ("mp4", "video/mp4"),
        ("mkv", "video/x-matroska"),
        ("ts", "video/mp2t"),
    ] {
        let uri = format!(
            "/Videos/{id}/stream.{container}?{}",
            video_query(&f, container)
        );
        let (status, headers, bytes) = fetch(&f, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(headers[header::ACCEPT_RANGES], "none");
        assert_eq!(headers[header::CONTENT_TYPE], content_type);
        let name = format!("out.{container}");
        assert_eq!(
            probe(&bytes, temp.path(), &name),
            "h264 aac,2",
            "{container}"
        );
    }
    let source = f.heat.id.as_uuid().simple();
    for (codec, container, expected) in [("mp3", "mp3", "mp3,2"), ("aac", "m4a", "aac,2")] {
        let uri = format!(
            "/Audio/{id}/stream.{container}?MediaSourceId={source}&DeviceId=d&PlaySessionId=a{codec}&AudioCodec={codec}&MaxAudioChannels=2"
        );
        let (status, _, bytes) = fetch(&f, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            probe(&bytes, temp.path(), &format!("out.{container}")),
            expected,
            "{codec}"
        );
    }
    let head = open(
        &f,
        Method::HEAD,
        &format!("/Videos/{id}/stream.mp4?{}", video_query(&f, "head")),
    )
    .await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CONTENT_TYPE], "video/mp4");
    assert!(
        f.transcodes
            .active_jobs()
            .iter()
            .all(|job| job.identity.play_session_id.as_deref() != Some("head")),
        "HEAD starts nothing"
    );
}

/// The job of `session`, once it shows up.
fn job_of(
    f: &Fixture,
    session: &str,
) -> Option<std::sync::Arc<jf_media::transcoding_job::TranscodingJob>> {
    f.transcodes.job_for_session(session)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn clients_that_stop_early(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    let id = f.heat.id;

    // Reading 64 KiB and hanging up ends the request; the progressive
    // timer (1.5 s here) kills the job and deletes its output.
    let uri = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "early"));
    let response = open(&f, Method::GET, &uri).await;
    assert_eq!(response.status(), StatusCode::OK);
    let output = job_of(&f, "early").expect("a job").identity.path.clone();
    let partial = body::to_bytes(response.into_body(), 64 * 1024).await;
    assert!(partial.is_err(), "more than 64 KiB were coming");
    for _ in 0..100 {
        if job_of(&f, "early").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(job_of(&f, "early").is_none(), "killed by its timer");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!output.exists(), "its output deleted");

    // A stopped playback kills its job while the response is still open.
    let uri = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "stopped"));
    let response = open(&f, Method::GET, &uri).await;
    assert_eq!(response.status(), StatusCode::OK);
    let job = job_of(&f, "stopped").expect("a job");
    let stopped = json!({"ItemId": f.heat.id.to_string(), "PlaySessionId": "stopped"});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(job.has_exited(), "ffmpeg stopped");
    let rest = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the body ends");
    assert!(!rest.is_empty());
}
