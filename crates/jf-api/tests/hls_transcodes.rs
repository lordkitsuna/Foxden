//! HLS through ffmpeg end to end: master and variant playlists, segments
//! in order and after a seek, stopping and timing out (real
//! jellyfin-ffmpeg; skipped when it is not installed).

mod common;

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use jf_core::FileData;
use jf_core::MediaType;
use jf_db::ItemKeyframes;
use jf_db::ItemMedia;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use sqlx::PgPool;
use tower::ServiceExt;

/// A 60 s 640x360 HEVC + 5.1 AC-3 Matroska file.
fn make_source(folder: &Path) -> PathBuf {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let path = folder.join("source.mkv");
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=25:duration=60",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=60,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0",
        ])
        .args([
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-x265-params",
            "log-level=error",
        ])
        .args(["-c:a", "ac3"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// Heat as the file at `path`.
async fn store_as_heat(f: &Fixture, path: &Path) {
    let probe = jf_probe::probe_file(path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path,
    };
    let info = jf_probe::media_info(&probe, &file);
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.path = Some(path.to_string_lossy().into_owned());
    heat.run_time_ticks = info.run_time_ticks;
    heat.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        total_bitrate: info.bitrate,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let media = ItemMedia {
        item: heat.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    let items = f.database.items();
    items.save_media(&[&media]).await.expect("media");
    let keyframes = ItemKeyframes {
        item: heat.id,
        keyframes: probe.keyframes.clone(),
    };
    items
        .save_keyframes(&[&keyframes])
        .await
        .expect("keyframes");
}

async fn fetch(f: &Fixture, method: Method, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(method)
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

fn query(f: &Fixture, session: &str) -> String {
    let source = f.heat.id.as_uuid().simple();
    format!(
        "MediaSourceId={source}&DeviceId=d&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&VideoBitrate=1500000&MaxAudioChannels=2&SegmentContainer=mp4&SegmentLength=2"
    )
}

/// The segment URLs of the variant playlist, the header first.
async fn segment_urls(f: &Fixture, session: &str) -> Vec<String> {
    let id = f.heat.id;
    let (status, master) = fetch(
        f,
        Method::GET,
        &format!("/Videos/{id}/master.m3u8?{}", query(f, session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "master");
    let master = String::from_utf8(master).expect("text");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let (status, playlist) = fetch(f, Method::GET, &format!("/Videos/{id}/{variant}")).await;
    assert_eq!(status, StatusCode::OK, "variant");
    let playlist = String::from_utf8(playlist).expect("text");
    let mut urls = Vec::new();
    for line in playlist.lines() {
        if let Some(header) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            urls.push(header.trim_end_matches('"').to_owned());
        } else if line.starts_with("hls1/") {
            urls.push(line.to_owned());
        }
    }
    urls.iter()
        .map(|url| format!("/Videos/{id}/{url}"))
        .collect()
}

fn probe_streams(bytes: &[u8], folder: &Path) -> String {
    let path = folder.join("probe.mp4");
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
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn files_of(folder: &Path, stem: &str) -> usize {
    std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter(|entry| {
                    entry
                        .as_ref()
                        .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(stem))
                })
                .count()
        })
        .unwrap_or(0)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn segments_in_order_and_after_a_seek(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    store_as_heat(&f, &make_source(temp.path())).await;
    let urls = segment_urls(&f, "p").await;
    assert!(urls[0].contains("/hls1/main/-1.mp4"), "{}", urls[0]);
    assert_eq!(urls.len(), 31, "a header and 30 segments of 2 s");

    let mut header = Vec::new();
    for (position, url) in urls.iter().take(4).enumerate() {
        let (status, bytes) = fetch(&f, Method::GET, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        if position == 0 {
            header = bytes;
        } else if position == 2 {
            let mut joined = header.clone();
            joined.extend(bytes);
            assert_eq!(probe_streams(&joined, temp.path()), "h264\naac,2");
        }
    }
    let jobs = f.transcodes.active_jobs();
    assert_eq!(jobs.len(), 1, "one ffmpeg for the playback");
    let playlist = jobs[0].identity.path.clone();
    let folder = playlist.parent().expect("folder").to_path_buf();
    let stem = playlist
        .file_stem()
        .expect("stem")
        .to_string_lossy()
        .into_owned();

    // Segment 25 is too far ahead to wait for: ffmpeg starts again there.
    let (status, bytes) = fetch(&f, Method::GET, &urls[26]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[26]);
    let mut joined = header.clone();
    joined.extend(bytes);
    assert_eq!(probe_streams(&joined, temp.path()), "h264\naac,2");
    let jobs = f.transcodes.active_jobs();
    assert_eq!(jobs.len(), 1, "the first job was stopped");
    assert!(folder.join(format!("{stem}25.mp4")).exists());
    assert!(
        !folder.join(format!("{stem}15.mp4")).exists(),
        "nothing between"
    );

    let stop = "/Videos/ActiveEncodings?deviceId=d&playSessionId=p";
    let (status, _) = fetch(&f, Method::DELETE, stop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(f.transcodes.active_jobs().is_empty());
    assert_eq!(files_of(&folder, &stem), 0, "the playback's files are gone");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn an_unpinged_playback_times_out(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    store_as_heat(&f, &make_source(temp.path())).await;
    let urls = segment_urls(&f, "quiet").await;
    let (status, _) = fetch(&f, Method::GET, &urls[1]).await;
    assert_eq!(status, StatusCode::OK);
    let playlist = f.transcodes.active_jobs()[0].identity.path.clone();
    let folder = playlist.parent().expect("folder").to_path_buf();
    let stem = playlist
        .file_stem()
        .expect("stem")
        .to_string_lossy()
        .into_owned();
    // 1.5 s without a ping once the request is done.
    for _ in 0..100 {
        if f.transcodes.active_jobs().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(f.transcodes.active_jobs().is_empty(), "killed by its timer");
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(files_of(&folder, &stem), 0, "and its files deleted");
}
