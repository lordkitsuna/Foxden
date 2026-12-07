//! P12.3b1: a transcode needed only for the audio copies the video and
//! encodes the audio, through ffmpeg (the native remuxer copies only):
//! HLS in MPEG-TS and fMP4 and progressive streams, probed (real
//! jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use sqlx::PgPool;
use tower::ServiceExt;

/// H.264 with a keyframe every 2 s (the segment length below).
const H264: [&str; 8] = [
    "-c:v",
    "libx264",
    "-preset",
    "ultrafast",
    "-crf",
    "30",
    "-g",
    "50",
];
/// HEVC with a keyframe every 2 s.
const HEVC: [&str; 8] = [
    "-c:v",
    "libx265",
    "-preset",
    "ultrafast",
    "-crf",
    "35",
    "-x265-params",
    "keyint=50:min-keyint=50:scenecut=0:log-level=error",
];

async fn fetch(f: &Fixture, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, bytes.to_vec())
}

/// The request of a client that plays `video_codecs` and AAC only.
fn query(f: &Fixture, session: &str, video_codecs: &str, container: &str) -> String {
    let source = f.heat.id.as_uuid().simple();
    format!(
        "MediaSourceId={source}&DeviceId=d&PlaySessionId={session}&VideoCodec={video_codecs}&AudioCodec=aac&VideoBitrate=20000000&MaxAudioChannels=2&SegmentContainer={container}&SegmentLength=2"
    )
}

/// The variant playlist's URLs (the fMP4 header first).
async fn segment_urls(f: &Fixture, query: &str) -> Vec<String> {
    let id = f.heat.id;
    let (status, master) = fetch(f, &format!("/Videos/{id}/master.m3u8?{query}")).await;
    assert_eq!(status, StatusCode::OK, "master");
    let master = String::from_utf8(master).expect("text");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let (status, playlist) = fetch(f, &format!("/Videos/{id}/{variant}")).await;
    assert_eq!(status, StatusCode::OK, "variant");
    let mut urls = Vec::new();
    for line in String::from_utf8(playlist).expect("text").lines() {
        if let Some(header) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            urls.push(format!("/Videos/{id}/{}", header.trim_end_matches('"')));
        } else if line.starts_with("hls1/") {
            urls.push(format!("/Videos/{id}/{line}"));
        }
    }
    urls
}

/// Each stream as `codec tag channels`, MPEG-TS's repeats dropped.
fn probe(bytes: &[u8], folder: &Path, name: &str) -> Vec<String> {
    let path = folder.join(name);
    std::fs::write(&path, bytes).expect("write");
    let ffprobe = common::real_ffmpeg().expect("ffmpeg").ffprobe;
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,codec_tag_string,channels",
        ])
        .args(["-of", "csv=p=0"])
        .arg(&path)
        .output()
        .expect("ffprobe runs");
    let mut streams: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let line = line.trim_end_matches(',').replace(',', " ");
        if !line.is_empty() && !streams.contains(&line) {
            streams.push(line);
        }
    }
    streams
}

/// The first lines (the command lines) of the fixture's ffmpeg logs.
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn hls_in_mpeg_ts_copies_h264(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_coded_source(temp.path(), 120, &H264)).await;
    let urls = segment_urls(&f, &query(&f, "ts", "h264", "ts")).await;
    let mut joined = Vec::new();
    for url in urls.iter().take(3) {
        let (status, bytes) = fetch(&f, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        joined.extend(bytes);
    }
    assert_eq!(
        probe(&joined, temp.path(), "out.ts"),
        ["h264 [27][0][0][0]", "aac [15][0][0][0] 2"]
    );
    let commands = logged_commands(&f);
    assert!(
        commands.contains("-codec:v:0 copy -bsf:v h264_mp4toannexb -start_at_zero"),
        "{commands}"
    );
    assert!(commands.contains("-codec:a:0 aac"), "{commands}");

    // A segment far ahead (a copy runs far ahead of any client) stands
    // alone, at its playlist time (plus MPEG-TS's 10 s). The probes above
    // can outlast the fixture's 1.5 s ping timeout under load: ping first,
    // as a player does.
    let ping = "/Sessions/Playing/Ping?playSessionId=ts";
    let (status, _) = common::send(&f, Method::POST, "admin-token", ping, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "pinged");
    let (status, bytes) = fetch(&f, &urls[40]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[40]);
    assert_eq!(
        probe(&bytes, temp.path(), "seek.ts"),
        ["h264 [27][0][0][0]", "aac [15][0][0][0] 2"]
    );
    let start = start_time(temp.path(), "seek.ts");
    assert!((89.9..=90.5).contains(&start), "segment 40 of 2 s: {start}");
}

/// The first video frame's time in the file written by `probe`.
fn start_time(folder: &Path, name: &str) -> f64 {
    let ffprobe = common::real_ffmpeg().expect("ffmpeg").ffprobe;
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "stream=start_time",
        ])
        .args(["-of", "csv=p=0"])
        .arg(folder.join(name))
        .output()
        .expect("ffprobe runs");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .next()
        .and_then(|line| line.trim().parse().ok())
        .expect("a start time")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn hls_in_fmp4_copies_hevc_as_hvc1(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_coded_source(temp.path(), 20, &HEVC)).await;
    let urls = segment_urls(&f, &query(&f, "mp4", "hevc,h264", "mp4")).await;
    assert!(urls[0].contains("/hls1/main/-1.mp4"), "{}", urls[0]);
    let mut joined = Vec::new();
    for url in urls.iter().take(4) {
        let (status, bytes) = fetch(&f, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        joined.extend(bytes);
    }
    assert_eq!(
        probe(&joined, temp.path(), "out.mp4"),
        ["hevc hvc1", "aac mp4a 2"]
    );
    let commands = logged_commands(&f);
    assert!(
        commands.contains("-codec:v:0 copy -tag:v:0 hvc1"),
        "{commands}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn progressive_streams_copy_the_video(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_coded_source(temp.path(), 8, &H264)).await;
    let id = f.heat.id;
    for (container, expected) in [
        ("ts", ["h264 [27][0][0][0]", "aac [15][0][0][0] 2"]),
        ("mp4", ["h264 avc1", "aac mp4a 2"]),
        ("mkv", ["h264 [0][0][0][0]", "aac [0][0][0][0] 2"]),
    ] {
        let uri = format!(
            "/Videos/{id}/stream.{container}?{}",
            query(&f, container, "h264", "ts")
        );
        let (status, bytes) = fetch(&f, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            probe(&bytes, temp.path(), &format!("out.{container}")),
            expected,
            "{container}"
        );
    }
    let commands = logged_commands(&f);
    assert!(
        !commands.contains("libx264"),
        "nothing re-encoded the video: {commands}"
    );
}

/// `testdata/media/hevc_dovi_p8.mp4` (1 s of Dolby Vision profile 8.1)
/// with 5.1 AC-3 beside it, in Matroska. ffmpeg's muxers drop the
/// record, so `scripts/add-dovi-record.py` adds it back, as for the
/// fixtures.
fn dolby_vision_source(folder: &Path) -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let plain = folder.join("plain.mkv");
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg").ffmpeg;
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(root.join("testdata/media/hevc_dovi_p8.mp4"))
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0",
        ])
        .args(["-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "ac3"])
        .arg(&plain)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is muxed");
    // Profile 8.1, as `scripts/gen-probe-fixtures.sh` writes it.
    let record = format!("0100102510{}", "0".repeat(38));
    let path = folder.join("dovi.mkv");
    let status = Command::new("python3")
        .arg(root.join("scripts/add-dovi-record.py"))
        .arg(&plain)
        .arg(&path)
        .args(["dvvC", &record])
        .status()
        .expect("python3 runs");
    assert!(status.success(), "the record is added");
    path
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn dolby_vision_copies_are_tagged_for_dolby_vision_players(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &dolby_vision_source(temp.path())).await;
    for (session, ranges, tag) in [
        ("dovi", "SDR,HDR10,DOVI", "dvh1"),
        ("hdr10", "SDR,HDR10", "hvc1"),
    ] {
        let query = format!(
            "{}&hevc-rangetype={ranges}",
            query(&f, session, "hevc", "mp4")
        );
        let urls = segment_urls(&f, &query).await;
        let mut joined = Vec::new();
        for url in urls.iter().take(2) {
            let (status, bytes) = fetch(&f, url).await;
            assert_eq!(status, StatusCode::OK, "{url}");
            joined.extend(bytes);
        }
        let name = format!("{session}.mp4");
        assert_eq!(
            probe(&joined, temp.path(), &name),
            [format!("hevc {tag}"), "aac mp4a 2".to_owned()],
            "{ranges}"
        );
    }
    let commands = logged_commands(&f);
    assert!(
        commands.contains("-codec:v:0 copy -tag:v:0 dvh1 -strict -2"),
        "{commands}"
    );
}
