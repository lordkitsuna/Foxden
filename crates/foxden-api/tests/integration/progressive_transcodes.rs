//! Progressive streams through ffmpeg end to end: whole files in several
//! containers, a client that stops early, and a stopped playback (real
//! jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;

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
use foxden_api::TranscodingOptions;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoder_speeds::SpeedKey;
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
        "MediaSourceId={source}&DeviceId=admin-dev&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&VideoBitrate=1500000&MaxAudioChannels=2"
    )
}

#[foxden_test_database::test]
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
        assert_eq!(headers[header::CONTENT_SECURITY_POLICY], "sandbox");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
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
) -> Option<std::sync::Arc<foxden_media::transcoding_job::TranscodingJob>> {
    f.transcodes.job_for_session(session)
}

#[foxden_test_database::test]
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
    // Deleted after the kill; a loaded machine can take a while.
    for _ in 0..50 {
        if !output.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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

/// The ffmpeg command lines in the fixture's log folder.
fn logged_commands(f: &Fixture) -> String {
    let folder = f.data_path.parent().expect("data folder").join("log");
    let mut text = String::new();
    for entry in std::fs::read_dir(folder).expect("log folder") {
        let log = std::fs::read_to_string(entry.expect("entry").path()).unwrap_or_default();
        text.push_str(log.lines().next().unwrap_or_default());
        text.push('\n');
    }
    text
}

#[foxden_test_database::test]
async fn adaptive_presets_start_slower_and_learn(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 20)).await;
    let options = TranscodingOptions {
        adaptive_encoder_preset: true,
        ..TranscodingOptions::default()
    };
    f.config.save_transcoding(options).expect("saved");
    // 640x360 MPEG-2 into H.264: superfast (Jellyfin's progressive
    // default) has room to spare, so veryfast is tried.
    let key = SpeedKey {
        height_class: SpeedKey::height_class(360),
        source_codec: "mpeg2video".to_owned(),
        encoder: "libx264".to_owned(),
        preset: EncoderPreset::Superfast,
        others: 0,
        workers: 1,
    };
    f.encoder_speeds.record(key.clone(), 9.0);
    let id = f.heat.id;
    let uri = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "adaptive"));
    let (status, _, bytes) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(probe(&bytes, temp.path(), "out.ts"), "h264 aac,2");
    let commands = logged_commands(&f);
    assert!(commands.contains("-preset veryfast"), "{commands}");
    let tried = key.with_preset(EncoderPreset::Veryfast);
    // The speed is stored once ffmpeg has exited and its log is read,
    // which under a loaded test run can take seconds after the answer.
    for _ in 0..300 {
        if f.encoder_speeds.speed(&tried).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let learned = f.encoder_speeds.speed(&tried).unwrap_or_else(|| {
        let folder = f.data_path.parent().expect("data folder").join("log");
        let mut logs = String::new();
        for entry in std::fs::read_dir(folder).expect("log folder") {
            let path = entry.expect("entry").path();
            logs.push_str(&std::fs::read_to_string(path).unwrap_or_default());
        }
        panic!("veryfast not learned; the ffmpeg log:\n{logs}")
    });
    assert!(learned.speed > 0.0, "{learned:?}");
}

/// `/foxden/Streaming/Settings`: a user's streams past the limit are refused
/// (429), and `PlaybackInfo` answers `RateLimitExceeded` when the
/// server would have to make the stream.
#[foxden_test_database::test]
async fn streams_past_the_users_limit_are_refused(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    let id = f.heat.id;
    let (status, settings) = common::get(&f, "admin-token", "/foxden/Streaming/Settings").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings, r#"{"MaxStreamsPerUser":5}"#, "the default");
    let one = json!({"MaxStreamsPerUser": 1});
    let (status, _) = common::post(&f, "admin-token", "/foxden/Streaming/Settings", &one).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let first = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "first"));
    let running = open(&f, Method::GET, &first).await;
    assert_eq!(running.status(), StatusCode::OK);
    let second = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "second"));
    assert_eq!(
        open(&f, Method::GET, &second).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "a second stream"
    );
    let reused = first.replace("DeviceId=admin-dev", "DeviceId=other-dev");
    assert_eq!(
        open(&f, Method::GET, &reused).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the first play session again, for another device"
    );
    let ask = json!({
        "EnableDirectPlay": false,
        "EnableDirectStream": false,
        "DeviceProfile": {
            "TranscodingProfiles": [{"Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac", "Protocol": "hls"}]
        }
    });
    let (status, text) = common::post(
        &f,
        "admin-token",
        &format!("/Items/{id}/PlaybackInfo"),
        &ask,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let answer: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["ErrorCode"], "RateLimitExceeded", "{text}");

    let stopped = json!({"ItemId": id.to_string(), "PlaySessionId": "first"});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    drop(running);
    assert_eq!(
        open(&f, Method::GET, &second).await.status(),
        StatusCode::OK,
        "the first one ended"
    );
    let stopped = json!({"ItemId": id.to_string(), "PlaySessionId": "second"});
    common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
}

/// One stream has one progressive job: the same play session asked
/// again in another container (another output file) replaces its job
/// rather than adding one past the user's limit.
#[foxden_test_database::test]
async fn a_stream_asked_again_replaces_its_job(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    let id = f.heat.id;
    let one = json!({"MaxStreamsPerUser": 1});
    let (status, _) = common::post(&f, "admin-token", "/foxden/Streaming/Settings", &one).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let query = video_query(&f, "again");
    let first = open(&f, Method::GET, &format!("/Videos/{id}/stream.ts?{query}")).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first_job = job_of(&f, "again").expect("a job");
    let second = open(&f, Method::GET, &format!("/Videos/{id}/stream.mkv?{query}")).await;
    assert_eq!(second.status(), StatusCode::OK, "the same stream");
    assert!(first_job.has_exited(), "the first job was replaced");
    let running = f
        .transcodes
        .active_jobs()
        .iter()
        .filter(|job| job.identity.play_session_id.as_deref() == Some("again"))
        .filter(|job| !job.has_exited())
        .count();
    assert_eq!(running, 1, "one job for the stream");
    drop(first);
    drop(second);
    let stopped = json!({"ItemId": id.to_string(), "PlaySessionId": "again"});
    common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
}

/// A stream whose ffmpeg has finished no longer counts against the limit,
/// though its job is kept until its files are cleaned up.
#[foxden_test_database::test]
async fn finished_streams_do_not_count(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 2)).await;
    let id = f.heat.id;
    let one = json!({"MaxStreamsPerUser": 1});
    let (status, _) = common::post(&f, "admin-token", "/foxden/Streaming/Settings", &one).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let first = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "first"));
    let (status, _, bytes) = fetch(&f, &first).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!bytes.is_empty());
    for _ in 0..100 {
        if f.transcodes
            .active_jobs()
            .iter()
            .all(|job| job.has_exited())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let jobs = f.transcodes.active_jobs();
    assert!(
        !jobs.is_empty() && jobs.iter().all(|job| job.has_exited()),
        "the finished job is still listed"
    );
    let second = format!("/Videos/{id}/stream.ts?{}", video_query(&f, "second"));
    let (status, _, _) = fetch(&f, &second).await;
    assert_eq!(status, StatusCode::OK, "the finished stream does not count");
}
