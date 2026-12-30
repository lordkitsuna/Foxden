//! HLS through ffmpeg end to end: master and variant playlists, segments
//! in order and after a seek, stopping and timing out (real
//! jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use foxden_api::TranscodingOptions;
use sqlx::PgPool;
use tower::ServiceExt;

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
    // MPEG-TS repeats its streams under its program.
    let mut lines: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if !line.is_empty() && !lines.iter().any(|seen| seen == line) {
            lines.push(line.to_owned());
        }
    }
    lines.join("\n")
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

#[foxden_test_database::test]
async fn segments_in_order_and_after_a_seek(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    let urls = segment_urls(&f, "p").await;
    assert!(urls[0].contains("/hls1/main/-1.mp4"), "{}", urls[0]);
    assert!(
        urls.len() >= 300,
        "a header and about 300 segments of 2 s: {}",
        urls.len()
    );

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

    // Segment 290 is too far ahead to wait for: ffmpeg starts again there.
    let (status, bytes) = fetch(&f, Method::GET, &urls[291]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[291]);
    let mut joined = header.clone();
    joined.extend(bytes);
    assert_eq!(probe_streams(&joined, temp.path()), "h264\naac,2");
    let jobs = f.transcodes.active_jobs();
    assert_eq!(jobs.len(), 1, "the first job was stopped");
    assert!(folder.join(format!("{stem}290.mp4")).exists());
    assert!(
        !folder.join(format!("{stem}250.mp4")).exists(),
        "nothing between"
    );

    let stop = "/Videos/ActiveEncodings?deviceId=d&playSessionId=p";
    let (status, _) = fetch(&f, Method::DELETE, stop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(f.transcodes.active_jobs().is_empty());
    // The files go 1.5 s after the answer, as in Jellyfin.
    let deadline = Instant::now() + Duration::from_secs(10);
    while files_of(&folder, &stem) > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(files_of(&folder, &stem), 0, "the playback's files are gone");
}

#[foxden_test_database::test]
async fn an_unpinged_playback_times_out(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 60)).await;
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
    // Deleted once ffmpeg has exited, which may take a while under load.
    for _ in 0..150 {
        if files_of(&folder, &stem) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(files_of(&folder, &stem), 0, "and its files deleted");
}

/// The segment and header URLs of a live playlist, made absolute.
fn live_urls(f: &Fixture, text: &str) -> Vec<String> {
    let id = f.heat.id;
    let mut urls = Vec::new();
    for line in text.lines() {
        if let Some(header) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            urls.push(format!("/Videos/{id}/{}", header.trim_end_matches('"')));
        } else if line.starts_with("hls/") {
            urls.push(format!("/Videos/{id}/{line}"));
        }
    }
    urls
}

#[foxden_test_database::test]
async fn live_playlists_and_their_segments(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 60)).await;
    let id = f.heat.id;

    // MPEG-TS: an event playlist with at least three segments, served by
    // the legacy route.
    let live = format!(
        "/Videos/{id}/live.m3u8?{}",
        query(&f, "live").replace("&SegmentContainer=mp4", "")
    );
    let (status, text) = fetch(&f, Method::GET, &live).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(text).expect("text");
    assert!(text.contains("#EXT-X-PLAYLIST-TYPE:EVENT"), "{text}");
    assert!(text.matches("#EXTINF:").count() >= 3, "{text}");
    let urls = live_urls(&f, &text);
    assert!(
        urls[0].contains("/hls/") && urls[0].ends_with("0.ts"),
        "{urls:?}"
    );
    let (status, bytes) = fetch(&f, Method::GET, &urls[0]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[0]);
    assert_eq!(probe_streams(&bytes, temp.path()), "h264\naac,2");
    let (status, again) = fetch(&f, Method::GET, &live).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        f.transcodes.active_jobs().len(),
        1,
        "the written playlist is answered again"
    );
    assert!(String::from_utf8(again).expect("text").contains("#EXTINF:"));

    // fMP4: the header is found under the legacy route too.
    let live = format!("/Videos/{id}/live.m3u8?{}", query(&f, "live4"));
    let (status, text) = fetch(&f, Method::GET, &live).await;
    assert_eq!(status, StatusCode::OK);
    let urls = live_urls(&f, &String::from_utf8(text).expect("text"));
    assert!(urls[0].ends_with("-1.mp4"), "{urls:?}");
    let (status, header) = fetch(&f, Method::GET, &urls[0]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[0]);
    let (status, first) = fetch(&f, Method::GET, &urls[1]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[1]);
    let mut joined = header;
    joined.extend(first);
    assert_eq!(probe_streams(&joined, temp.path()), "h264\naac,2");

    for session in ["live", "live4"] {
        let stop = format!("/Videos/ActiveEncodings?deviceId=d&playSessionId={session}");
        let (status, _) = fetch(&f, Method::DELETE, &stop).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    assert!(f.transcodes.active_jobs().is_empty());
}

/// A source shorter than the segments `live.m3u8` waits for: the
/// playlist is answered once ffmpeg has finished, not waited for until
/// the client gives up.
#[foxden_test_database::test]
async fn a_live_playlist_of_a_short_source_is_answered(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 4)).await;
    let id = f.heat.id;
    let live = format!(
        "/Videos/{id}/live.m3u8?{}&MinSegments=20",
        query(&f, "short").replace("&SegmentContainer=mp4", "")
    );
    let answered =
        tokio::time::timeout(Duration::from_secs(60), fetch(&f, Method::GET, &live)).await;
    let (status, text) = answered.expect("answered once ffmpeg has finished");
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(text).expect("text");
    let count = text.matches("#EXTINF:").count();
    assert!((1..20).contains(&count), "{text}");
    let stop = "/Videos/ActiveEncodings?deviceId=d&playSessionId=short";
    let (status, _) = fetch(&f, Method::DELETE, stop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[foxden_test_database::test]
async fn legacy_routes_stay_in_the_transcode_folder(pool: PgPool) {
    let f = common::fixture(pool).await;
    let id = f.heat.id;
    let cases = [
        (
            format!("/Audio/{id}/hls/..%2Fsecret/stream.mp3"),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("/Audio/{id}/hls/nothing/stream.aac"),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/Videos/{id}/hls/p/..%2Fx.ts"),
            StatusCode::BAD_REQUEST,
        ),
        (format!("/Videos/{id}/hls/p/p0.ts"), StatusCode::NOT_FOUND),
    ];
    for (uri, status) in cases {
        let (answer, body) = fetch(&f, Method::GET, &uri).await;
        assert_eq!(answer, status, "{uri}: {}", String::from_utf8_lossy(&body));
    }
}

/// A file of the transcode folder is sent only when it is a regular
/// file: a symbolic link an exploited ffmpeg planted there is not
/// followed to the file it names (audit, 2026-12-25).
#[foxden_test_database::test]
async fn links_in_the_transcode_folder_are_not_followed(pool: PgPool) {
    let f = common::fixture(pool).await;
    let id = f.heat.id;
    let folder = f.state.transcode_folder();
    std::fs::create_dir_all(&folder).expect("transcode folder");
    let secret = folder.with_file_name("secret.txt");
    std::fs::write(&secret, "secret").expect("a file outside");
    std::fs::write(folder.join("plain.mp3"), "segment").expect("a segment");
    std::os::unix::fs::symlink(&secret, folder.join("linked.mp3")).expect("a link");
    std::fs::write(folder.join("abc.m3u8"), "#EXTM3U\n").expect("a playlist");
    std::os::unix::fs::symlink(&secret, folder.join("abc0.ts")).expect("a link");

    let (status, body) = fetch(
        &f,
        Method::GET,
        &format!("/Audio/{id}/hls/plain/stream.mp3"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"segment", "a regular file is sent");
    for uri in [
        format!("/Audio/{id}/hls/linked/stream.mp3"),
        format!("/Videos/{id}/hls/abc/abc0.ts"),
    ] {
        let (status, body) = fetch(&f, Method::GET, &uri).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{uri}: {}",
            String::from_utf8_lossy(&body)
        );
    }
}

/// The legacy video segment route looks for its playback's files by
/// their names: a `playlistId` that is the transcode folder's own name
/// matches none of them (Jellyfin matches the whole path; audit,
/// 2026-12-25).
#[foxden_test_database::test]
async fn legacy_segments_match_file_names(pool: PgPool) {
    let f = common::fixture(pool).await;
    let id = f.heat.id;
    let folder = f.state.transcode_folder();
    std::fs::create_dir_all(&folder).expect("transcode folder");
    std::fs::write(folder.join("abc.m3u8"), "#EXTM3U\n").expect("a playlist");
    std::fs::write(folder.join("abc0.ts"), "segment").expect("a segment");
    let folder_name = folder
        .file_name()
        .expect("a folder name")
        .to_string_lossy()
        .to_lowercase();

    let (status, body) = fetch(&f, Method::GET, &format!("/Videos/{id}/hls/abc/abc0.ts")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(body, b"segment");
    let uri = format!("/Videos/{id}/hls/{folder_name}/abc0.ts");
    let (status, body) = fetch(&f, Method::GET, &uri).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "{uri}: {}",
        String::from_utf8_lossy(&body)
    );
}

/// The first lines (the command lines) of the fixture's ffmpeg logs.
fn logged_commands(f: &Fixture) -> Vec<String> {
    let folder = f.data_path.parent().expect("data folder").join("log");
    let mut commands = Vec::new();
    for entry in std::fs::read_dir(folder).expect("log folder") {
        let log = std::fs::read_to_string(entry.expect("entry").path()).unwrap_or_default();
        commands.push(log.lines().next().unwrap_or_default().to_owned());
    }
    commands
}

/// The last `-start_number` of the logged commands with `preset`.
fn start_number_with(f: &Fixture, preset: &str) -> Option<usize> {
    let mut last = None;
    for command in logged_commands(f) {
        if !command.contains(&format!("-preset {preset} ")) {
            continue;
        }
        let mut words = command.split(' ');
        let start = words
            .find(|word| *word == "-start_number")
            .and_then(|_| words.next())
            .and_then(|number| number.parse::<usize>().ok());
        last = last.max(start);
    }
    last
}

/// Waits `seconds`, pinging playback `p` as a player does.
async fn play_for(f: &Fixture, seconds: u64) {
    for _ in 0..seconds * 2 {
        let (status, _) = fetch(f, Method::POST, "/Sessions/Playing/Ping?playSessionId=p").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "pinged");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn adaptive_options(margin: f32, hold_seconds: u32) -> TranscodingOptions {
    TranscodingOptions {
        adaptive_encoder_preset: true,
        adaptive_preset_margin: margin,
        adaptive_preset_during_playback: true,
        adaptive_preset_hold_seconds: hold_seconds,
        ..TranscodingOptions::default()
    }
}

/// ffmpeg's errors decoding `bytes`, and the gaps over 0.1 s (or steps
/// back of more than 0.2 s) between its video frames.
fn decode_problems(bytes: &[u8], folder: &Path) -> (String, Vec<String>) {
    let path = folder.join("joined.mp4");
    std::fs::write(&path, bytes).expect("write");
    let binary = common::real_ffmpeg().expect("ffmpeg");
    let decode = Command::new(&binary.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&path)
        .args(["-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    let frames = Command::new(&binary.ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "frame=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .expect("ffprobe runs");
    let times: Vec<f64> = String::from_utf8_lossy(&frames.stdout)
        .lines()
        .filter_map(|line| line.trim().trim_end_matches(',').parse().ok())
        .collect();
    let mut gaps = Vec::new();
    for pair in times.windows(2) {
        // A restart seeks without `-accurate_seek` (as Jellyfin's do), so
        // the new encode may begin a few frames early: a short overlap,
        // which players replace. A gap is never allowed.
        if !(-0.2..=0.1).contains(&(pair[1] - pair[0])) {
            gaps.push(format!("{} -> {}", pair[0], pair[1]));
        }
    }
    // Where two encodes meet, B-frames repeat one decode time (as at
    // Jellyfin's own restarts); the null muxer notes it, decoding is fine.
    let mut errors = String::new();
    for line in String::from_utf8_lossy(&decode.stderr).lines() {
        if !line.contains("non monotonically increasing dts") {
            errors.push_str(line);
            errors.push('\n');
        }
    }
    (errors, gaps)
}

#[foxden_test_database::test]
async fn presets_change_at_segment_boundaries(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    f.config
        .save_transcoding(adaptive_options(2.0, 2))
        .expect("saved");
    let urls = segment_urls(&f, "p").await;
    let mut joined = Vec::new();
    let mut first = None;
    for url in urls.iter().take(5) {
        let (status, bytes) = fetch(&f, Method::GET, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        joined.extend(bytes);
        // Taken while a segment was just served, so the encode runs (on a
        // loaded host it may not by the end of the loop).
        if first.is_none() {
            first = f.transcodes.active_jobs().first().map(Arc::clone);
        }
    }
    let header = fetch(&f, Method::GET, &urls[0]).await.1;
    let first = first.expect("the encode ran while its segments were served");
    assert!(
        logged_commands(&f)
            .iter()
            .any(|command| command.contains("-preset veryfast ") && command.contains(":ref=1")),
        "Jellyfin's veryfast, its reference frames pinned: {:?}",
        logged_commands(&f)
    );

    // Far faster than twice real time for the hold: one step slower, at
    // the segment being written; at once another request changes nothing.
    play_for(&f, 3).await;
    let (status, bytes) = fetch(&f, Method::GET, &urls[5]).await;
    assert_eq!(status, StatusCode::OK);
    joined.extend(bytes);
    let second = Arc::clone(&f.transcodes.active_jobs()[0]);
    assert!(!Arc::ptr_eq(&first, &second), "restarted");
    let at = start_number_with(&f, "faster").expect("a faster job");
    assert!(at > 6, "two complete segments ahead of the client: {at}");
    let (status, bytes) = fetch(&f, Method::GET, &urls[6]).await;
    assert_eq!(status, StatusCode::OK);
    joined.extend(bytes);
    assert!(
        Arc::ptr_eq(&second, &f.transcodes.active_jobs()[0]),
        "held for the hold"
    );
    f.config
        .save_transcoding(adaptive_options(2.0, 600))
        .expect("saved");
    for url in &urls[7..at + 4] {
        let (status, bytes) = fetch(&f, Method::GET, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        joined.extend(bytes);
    }
    assert_eq!(
        fetch(&f, Method::GET, &urls[0]).await.1,
        header,
        "the header written again is the client's"
    );
    let folder = temp.path().to_path_buf();
    let (errors, gaps) = tokio::task::spawn_blocking(move || decode_problems(&joined, &folder))
        .await
        .expect("probed");
    assert_eq!(
        errors, "",
        "segments across the change decode with the first header"
    );
    assert!(
        gaps.is_empty(),
        "no gap or overlap at segment {at}: {gaps:?}"
    );

    // Under the margin (raised to 1000 here): one step back to veryfast.
    f.config
        .save_transcoding(adaptive_options(1000.0, 3))
        .expect("saved");
    play_for(&f, 4).await;
    let (status, _) = fetch(&f, Method::GET, &urls[at + 4]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !Arc::ptr_eq(&second, &f.transcodes.active_jobs()[0]),
        "restarted faster: exited {}, {:?}",
        second.has_exited(),
        second.running_encode()
    );
    let back = start_number_with(&f, "veryfast");
    assert!(
        back.is_some_and(|back| back > at),
        "{:?}",
        logged_commands(&f)
    );
}

fn parallel_options() -> TranscodingOptions {
    TranscodingOptions {
        segment_parallel_workers: 2,
        segment_parallel_chunk_seconds: 10,
        ..TranscodingOptions::default()
    }
}

#[foxden_test_database::test]
async fn segment_parallel_workers_make_one_continuous_stream(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    f.config
        .save_transcoding(parallel_options())
        .expect("saved");
    let urls = segment_urls(&f, "p").await;
    // The header and segments 0-24: five chunks of five 2 s segments.
    let mut joined = Vec::new();
    for url in urls.iter().take(26) {
        let (status, bytes) = fetch(&f, Method::GET, url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
        joined.extend(bytes);
    }
    let jobs = f.transcodes.active_jobs();
    assert_eq!(jobs.len(), 1, "one job for the playback");
    assert!(jobs[0].is_parallel(), "run by a group");
    let commands = logged_commands(&f);
    for first in [0, 5, 10, 15, 20] {
        assert!(
            commands
                .iter()
                .any(|command| command.contains(&format!("-start_number {first} "))),
            "a worker for chunk {first}: {commands:?}"
        );
    }
    // Two workers share the logical cores.
    let threads = format!(
        " -threads {} ",
        (foxden_media::cpu_cores::logical() / 2).max(1)
    );
    assert!(
        commands
            .iter()
            .all(|command| !command.contains("-noaccurate_seek") && command.contains(&threads)),
        "exact seeks, the cores split: {commands:?}"
    );
    let folder = temp.path().to_path_buf();
    let (errors, gaps) = tokio::task::spawn_blocking(move || decode_problems(&joined, &folder))
        .await
        .expect("probed");
    assert_eq!(errors, "", "the chunks decode with the first header");
    assert!(gaps.is_empty(), "no gap where chunks meet: {gaps:?}");
}

#[foxden_test_database::test]
async fn a_segment_parallel_group_restarts_at_a_far_seek(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 600)).await;
    f.config
        .save_transcoding(parallel_options())
        .expect("saved");
    let urls = segment_urls(&f, "p").await;
    // Right after the header the first worker is alone on chunk 0 (the
    // others wait for its first segment), far from segment 280.
    let (status, header) = fetch(&f, Method::GET, &urls[0]).await;
    assert_eq!(status, StatusCode::OK);
    let first = Arc::clone(&f.transcodes.active_jobs()[0]);
    assert!(
        first.chunk_status(280).is_none(),
        "nobody has taken segment 280 yet"
    );
    let (status, bytes) = fetch(&f, Method::GET, &urls[281]).await;
    assert_eq!(status, StatusCode::OK, "{}", urls[281]);
    let jobs = f.transcodes.active_jobs();
    assert_eq!(jobs.len(), 1, "the first group was stopped");
    assert!(!Arc::ptr_eq(&first, &jobs[0]), "a new group");
    assert_eq!(
        jobs[0].parallel_frontier().map(|frontier| frontier >= 280),
        Some(true)
    );
    let mut joined = header;
    joined.extend(bytes);
    assert_eq!(probe_streams(&joined, temp.path()), "h264\naac,2");
    assert!(
        logged_commands(&f)
            .iter()
            .any(|command| command.contains("-ss 00:09:20.000 -i ")
                && command.contains("-start_number 280 ")),
        "an exact seek to 560 s: {:?}",
        logged_commands(&f)
    );
}

/// A session playing by transcode shows what its device's transcode
/// makes (`TranscodingInfo`, as Jellyfin's `ReportTranscodingProgress`).
#[foxden_test_database::test]
async fn a_transcoding_session_shows_its_transcode(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    common::store_as_heat(&f, &common::make_source(temp.path(), 60)).await;
    let playing = serde_json::json!({
        "ItemId": f.heat.id.as_uuid().simple().to_string(),
        "PlayMethod": "Transcode",
        "PlaySessionId": "t",
    });
    let (status, text) = common::post(&f, "admin-token", "/Sessions/Playing", &playing).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let sessions = || async {
        let (status, body) = fetch(&f, Method::GET, "/Sessions").await;
        assert_eq!(status, StatusCode::OK);
        let sessions: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
        sessions
            .as_array()
            .expect("a list")
            .iter()
            .find(|session| session["NowPlayingItem"].is_object())
            .cloned()
            .expect("the playing session")
    };
    let session = sessions().await;
    assert!(
        session.get("TranscodingInfo").is_none(),
        "nothing yet: {session}"
    );
    let device = session["DeviceId"].as_str().expect("a device").to_owned();

    let urls = segment_urls(&f, "t").await;
    for url in urls.iter().take(3) {
        let url = url.replace("DeviceId=d&", &format!("DeviceId={device}&"));
        let (status, _) = fetch(&f, Method::GET, &url).await;
        assert_eq!(status, StatusCode::OK, "{url}");
    }
    // Reported once the job runs (a start before it plays directly, as
    // Jellyfin's `ValidatePlayMethod` decides).
    let (status, text) =
        common::post(&f, "admin-token", "/Sessions/Playing/Progress", &playing).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let info = sessions().await["TranscodingInfo"].clone();
    assert_eq!(info["VideoCodec"], "h264", "{info}");
    assert_eq!(info["AudioCodec"], "aac", "{info}");
    assert_eq!(info["Container"], "mp4", "{info}");
    assert_eq!(info["IsVideoDirect"], false, "{info}");
    assert_eq!(info["AudioChannels"], 2, "{info}");
    assert!(
        info["Width"].as_i64().is_some_and(|width| width > 0),
        "{info}"
    );
    assert!(
        info["Bitrate"].as_i64().is_some_and(|rate| rate > 0),
        "{info}"
    );
    assert!(info["CompletionPercentage"].is_number(), "{info}");
}
