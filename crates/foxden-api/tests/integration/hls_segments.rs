//! `main.m3u8` and the HLS segment routes on a real Matroska clip
//! (`testdata/media/h264_aac_subs.mkv`): every segment the playlist names
//! is fetched, and the concatenation is read back by jellyfin-ffmpeg when
//! it is installed (`JELLYFIN_FFMPEG_DIR`).

use crate::common;

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::FileData;
use foxden_core::MediaType;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

const CLIP: &str = "h264_aac_subs.mkv";

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn get(f: &Fixture, uri: &str) -> Answer {
    let request = Request::builder()
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    Answer {
        status,
        headers,
        body: bytes.to_vec(),
    }
}

fn clip() -> PathBuf {
    media(CLIP)
}

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

fn ffmpeg_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    dir.join("ffprobe").exists().then_some(dir)
}

/// Heat as the clip, probed and stored as a scan stores it.
async fn clip_heat(f: &Fixture) {
    store_as_heat(f, &clip(), MediaType::Video).await;
}

/// Heat as the file at `path`.
async fn store_as_heat(f: &Fixture, path: &Path, media_type: MediaType) {
    let probe = foxden_probe::probe_file(path).expect("probe");
    let kind = match media_type {
        MediaType::Audio => ProbedItem::Audio,
        _ => ProbedItem::Video,
    };
    let file = ProbedFile {
        item: kind,
        video_type: None,
        path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    let mut heat = f.heat.clone();
    heat.media_type = Some(media_type);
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

/// Heat's streams, as the file at `video`, as a scan stores them with
/// the SubRip `sidecar`: the sidecar numbered 0, the file's own streams
/// after it (Jellyfin 10.11).
async fn add_sidecar(f: &Fixture, video: &Path, sidecar: &Path) {
    let probe = foxden_probe::probe_file(video).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path: video,
    };
    let mut streams = foxden_probe::media_info(&probe, &file).streams;
    for stream in &mut streams {
        stream.index += 1;
    }
    let mut subtitle = foxden_core::MediaStream::new(0, foxden_core::MediaStreamType::Subtitle);
    subtitle.codec = Some("subrip".to_owned());
    subtitle.path = Some(sidecar.to_string_lossy().into_owned());
    subtitle.is_external = true;
    streams.insert(0, subtitle);
    let media = ItemMedia {
        item: f.heat.id,
        streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

/// The query of a playback of the two second clip in one second segments.
fn query(f: &Fixture, extra: &str) -> String {
    let source = f.heat.id.as_uuid().simple();
    let audio = if extra.contains("AudioCodec") {
        ""
    } else {
        "&AudioCodec=aac"
    };
    format!(
        "?MediaSourceId={source}&DeviceId=d&PlaySessionId=p&VideoCodec=h264&SegmentLength=1{audio}{extra}"
    )
}

/// The main playlist's segment URLs, as absolute paths.
async fn segment_uris(f: &Fixture, extra: &str) -> Vec<String> {
    playlist_uris(f, "Videos", &query(f, extra)).await
}

/// The segment URLs of `/{root}/{itemId}/main.m3u8{query}`.
async fn playlist_uris(f: &Fixture, root: &str, query: &str) -> Vec<String> {
    let uri = format!("/{root}/{}/main.m3u8{query}", f.heat.id);
    let answer = get(f, &uri).await;
    let text = String::from_utf8(answer.body).expect("UTF-8");
    assert_eq!(answer.status, StatusCode::OK, "{text}");
    let content_type = answer.headers.get(header::CONTENT_TYPE).expect("type");
    assert_eq!(
        content_type, "application/vnd.apple.mpegurl",
        "playlist type"
    );
    let mut uris = Vec::new();
    for line in text.lines() {
        let relative = line
            .strip_prefix("#EXT-X-MAP:URI=\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| (!line.starts_with('#')).then_some(line));
        if let Some(relative) = relative {
            assert!(relative.starts_with("hls1/main/"), "{line}");
            uris.push(format!("/{root}/{}/{relative}", f.heat.id));
        }
    }
    assert!(!uris.is_empty(), "segments: {text}");
    uris
}

/// Every segment, concatenated.
async fn fetch_all(f: &Fixture, uris: &[String], content_type: &str) -> Vec<u8> {
    let mut joined = Vec::new();
    for uri in uris {
        let answer = get(f, uri).await;
        assert_eq!(answer.status, StatusCode::OK, "{uri}");
        assert_eq!(
            answer.headers.get(header::CONTENT_TYPE).expect("type"),
            content_type,
            "{uri}"
        );
        assert_eq!(
            answer.headers.get(header::CONTENT_SECURITY_POLICY),
            Some(&HeaderValue::from_static("sandbox")),
            "{uri}"
        );
        assert!(!answer.body.is_empty(), "{uri}");
        joined.extend_from_slice(&answer.body);
    }
    joined
}

/// Per output stream (the first two): each packet's size and CRC-32, or
/// `None` without jellyfin-ffmpeg; ffprobe must report no error.
fn packets(path: &Path) -> Option<Vec<Vec<String>>> {
    let tools = ffmpeg_dir()?;
    let output = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-show_entries", "packet=stream_index,size"])
        .args(["-show_data_hash", "CRC32", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.trim().is_empty(), "{}: {errors}", path.display());
    let mut streams: Vec<Vec<String>> = vec![Vec::new(); 2];
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.trim_end_matches(',').splitn(2, ',');
        let index: usize = fields
            .next()
            .and_then(|value| value.parse().ok())
            .expect("index");
        if let Some(stream) = streams.get_mut(index) {
            stream.push(fields.next().unwrap_or_default().to_owned());
        }
    }
    Some(streams)
}

fn write(name: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("write");
    path
}

#[foxden_test_database::test]
async fn fmp4_segments_carry_the_source_packets(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let uris = segment_uris(&f, "&SegmentContainer=mp4").await;
    assert!(uris[0].contains("/hls1/main/-1.mp4?"), "{}", uris[0]);
    assert_eq!(uris.len(), 3, "the init segment and two media segments");
    let joined = fetch_all(&f, &uris, "video/mp4").await;
    let output = write("hls_segments.mp4", &joined);
    if let (Some(segments), Some(source)) = (packets(&output), packets(&clip())) {
        assert_eq!(segments, source, "the video and audio packets, unchanged");
    }
}

#[foxden_test_database::test]
async fn sidecars_shift_the_stream_numbers(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    add_sidecar(&f, &clip(), Path::new("/media/heat.en.srt")).await;
    let uris = segment_uris(&f, "&SegmentContainer=mp4").await;
    let joined = fetch_all(&f, &uris, "video/mp4").await;
    let output = write("hls_segments_sidecar.mp4", &joined);
    if let (Some(segments), Some(source)) = (packets(&output), packets(&clip())) {
        assert_eq!(
            segments, source,
            "the file's video and audio by their positions in it, not their numbers"
        );
    }
}

#[foxden_test_database::test]
async fn ts_segments_carry_every_packet(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let uris = segment_uris(&f, "").await;
    assert!(uris[0].contains("/hls1/main/0.ts?"), "{}", uris[0]);
    assert_eq!(uris.len(), 2, "two segments of the two second clip");
    let joined = fetch_all(&f, &uris, "video/mp2t").await;
    let output = write("hls_segments.ts", &joined);
    if let (Some(segments), Some(source)) = (packets(&output), packets(&clip())) {
        for (stream, (ours, theirs)) in segments.iter().zip(&source).enumerate() {
            assert_eq!(ours.len(), theirs.len(), "stream {stream}: packet count");
        }
    }
}

#[foxden_test_database::test]
async fn segment_requests_jellyfin_refuses(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let id = f.heat.id;
    let ticks = "&runtimeTicks=0&actualSegmentLengthTicks=10000000";
    let fmp4 = "&SegmentContainer=mp4";
    let cases = [
        (
            format!("-1.ts{}{ticks}", query(&f, "")),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("99.ts{}{ticks}", query(&f, "")),
            StatusCode::NOT_FOUND,
        ),
        (format!("0.ts{}", query(&f, "")), StatusCode::BAD_REQUEST),
        (
            format!("x.ts{}{ticks}", query(&f, "")),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("0.t s{}{ticks}", query(&f, "")),
            StatusCode::BAD_REQUEST,
        ),
        (format!("0{}{ticks}", query(&f, "")), StatusCode::NOT_FOUND),
        (
            format!("0.ts{}{ticks}&StartTimeTicks=5", query(&f, "")),
            StatusCode::BAD_REQUEST,
        ),
        (
            format!("0.mp4{}{ticks}", query(&f, "&AudioCodec=mp3")),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (format!("-1.mp4{}{ticks}", query(&f, fmp4)), StatusCode::OK),
    ];
    for (rest, status) in cases {
        let uri = format!("/Videos/{id}/hls1/main/{rest}").replace(' ', "%20");
        let answer = get(&f, &uri).await;
        assert_eq!(answer.status, status, "{uri}");
    }
}

#[foxden_test_database::test]
async fn audio_hls_remuxes_an_audio_file(pool: PgPool) {
    let f = common::fixture(pool).await;
    let path = media("aac_stereo.mka");
    store_as_heat(&f, &path, MediaType::Audio).await;
    let source = f.heat.id.as_uuid().simple();
    let base = format!("?MediaSourceId={source}&DeviceId=d&PlaySessionId=a&AudioCodec=aac");
    let master = get(&f, &format!("/Audio/{}/master.m3u8{base}", f.heat.id)).await;
    let text = String::from_utf8(master.body).expect("UTF-8");
    assert_eq!(master.status, StatusCode::OK, "{text}");
    assert!(
        text.contains(",CODECS=\"mp4a.40.2\"\nmain.m3u8?"),
        "audio only: {text}"
    );
    for (extra, extension, content_type) in [
        ("&SegmentLength=1&SegmentContainer=mp4", "mp4", "video/mp4"),
        ("&SegmentLength=1", "ts", "video/mp2t"),
    ] {
        let uris = playlist_uris(&f, "Audio", &format!("{base}{extra}")).await;
        let joined = fetch_all(&f, &uris, content_type).await;
        let output = write(&format!("hls_audio.{extension}"), &joined);
        if let (Some(segments), Some(source)) = (packets(&output), packets(&path)) {
            assert_eq!(
                segments[0].len(),
                source[0].len(),
                "{extension}: every audio packet"
            );
            if extension == "mp4" {
                assert_eq!(segments[0], source[0], "unchanged in fMP4");
            }
        }
    }
}

/// The GPU transcode clip at 256 wide and 1 Mbit/s, in one second
/// segments of `container`, served by a server without ffmpeg: every
/// segment comes from the GPU path. The concatenation decodes cleanly
/// with every source picture.
#[cfg(feature = "gpu")]
async fn check_gpu_playback(pool: PgPool, container: &str, content_type: &str) {
    let Some(f) = common::fixture_with_gpu_only(pool).await else {
        return;
    };
    let path = media("gpu_h264_aac.mp4");
    store_as_heat(&f, &path, MediaType::Video).await;
    let extra = format!("&SegmentContainer={container}&MaxWidth=256&VideoBitRate=1000000");
    let uris = segment_uris(&f, &extra).await;
    let media_segments = uris.iter().filter(|uri| !uri.contains("/-1.")).count();
    assert_eq!(media_segments, 4, "four one second segments");
    let joined = fetch_all(&f, &uris, content_type).await;
    let output = write(&format!("gpu_hls.{container}"), &joined);
    let Some(tools) = ffmpeg_dir() else {
        return;
    };
    let probe = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0", "-count_frames"])
        .args([
            "-show_entries",
            "stream=width,height,nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(&output)
        .output()
        .expect("ffprobe runs");
    let errors = String::from_utf8_lossy(&probe.stderr);
    assert!(errors.trim().is_empty(), "{errors}");
    // MPEG-TS lists the stream under its program too.
    let printed = String::from_utf8_lossy(&probe.stdout);
    assert_eq!(
        printed.lines().next().unwrap_or_default(),
        "256,192,96",
        "the size asked for and every picture of the four seconds"
    );
}

#[cfg(feature = "gpu")]
#[foxden_test_database::test]
async fn gpu_transcodes_serve_fmp4_segments(pool: PgPool) {
    check_gpu_playback(pool, "mp4", "video/mp4").await;
}

#[cfg(feature = "gpu")]
#[foxden_test_database::test]
async fn gpu_transcodes_serve_ts_segments(pool: PgPool) {
    check_gpu_playback(pool, "ts", "video/mp2t").await;
}

/// The luma planes of the 256x192 video in `path`, decoded by ffmpeg.
/// A GPU playback whose source the GPU cannot open (the file became
/// MPEG-4 Part 2 after it was stored as H.264) is tried once more, then
/// made by ffmpeg from its first segment on: every segment is served
/// and the stream decodes cleanly.
#[cfg(feature = "gpu")]
#[foxden_test_database::test]
async fn gpu_playbacks_that_cannot_open_fall_back_to_ffmpeg(pool: PgPool) {
    let Some(f) = common::fixture_with_gpu_and_ffmpeg(pool).await else {
        return;
    };
    let tools = ffmpeg_dir().expect("jellyfin-ffmpeg is installed");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gpu_fallback_source.mp4");
    std::fs::copy(media("gpu_h264_aac.mp4"), &path).expect("copies the clip");
    store_as_heat(&f, &path, MediaType::Video).await;
    let converted = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gpu_fallback_mpeg4.mp4");
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-v", "error", "-y", "-i"])
        .arg(&path)
        .args(["-c:v", "mpeg4", "-q:v", "4", "-c:a", "copy"])
        .arg(&converted)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the clip converts");
    std::fs::rename(&converted, &path).expect("replaces the source");
    let extra = "&SegmentContainer=mp4&MaxWidth=256&VideoBitRate=1000000";
    let uris = segment_uris(&f, extra).await;
    let joined = fetch_all(&f, &uris, "video/mp4").await;
    let output = write("gpu_fallback.mp4", &joined);
    let probe = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0", "-count_frames"])
        .args(["-show_entries", "stream=codec_name,width,nb_read_frames"])
        .args(["-of", "csv=p=0"])
        .arg(&output)
        .output()
        .expect("ffprobe runs");
    let errors = String::from_utf8_lossy(&probe.stderr);
    assert!(errors.trim().is_empty(), "{errors}");
    assert_eq!(
        String::from_utf8_lossy(&probe.stdout).trim(),
        "h264,256,96",
        "ffmpeg's H.264 at the size asked for, every picture of the four seconds"
    );
}

#[cfg(feature = "gpu")]
fn luma_frames(tools: &Path, path: &Path) -> Vec<Vec<u8>> {
    let output = Command::new(tools.join("ffmpeg"))
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(output.status.success(), "{path:?} decodes");
    output
        .stdout
        .as_chunks::<{ 256 * 192 }>()
        .0
        .iter()
        .map(|frame| frame.to_vec())
        .collect()
}

/// P16.10e: a SubRip sidecar burnt in by the GPU path (found by the
/// segment route, drawn by foxden-ass) changes the pictures it shows on, and
/// only those.
#[cfg(feature = "gpu")]
#[foxden_test_database::test]
async fn gpu_transcodes_burn_in_a_subrip_sidecar(pool: PgPool) {
    let Some(f) = common::fixture_with_gpu_only(pool).await else {
        return;
    };
    let path = media("gpu_h264_aac.mp4");
    store_as_heat(&f, &path, MediaType::Video).await;
    let temp = tempfile::tempdir().expect("temp dir");
    let sidecar = temp.path().join("heat.srt");
    let cue = "1\n00:00:01,000 --> 00:00:03,000\nBurnt in on the GPU\n";
    std::fs::write(&sidecar, cue).expect("srt");
    add_sidecar(&f, &path, &sidecar).await;
    let extra = "&SegmentContainer=mp4&MaxWidth=256&VideoBitRate=1000000";
    let plain = fetch_all(&f, &segment_uris(&f, extra).await, "video/mp4").await;
    let burning = format!("{extra}&SubtitleStreamIndex=0&SubtitleMethod=Encode");
    let burnt = fetch_all(&f, &segment_uris(&f, &burning).await, "video/mp4").await;
    let Some(tools) = ffmpeg_dir() else {
        return;
    };
    let plain = luma_frames(&tools, &write("gpu_plain.mp4", &plain));
    let burnt = luma_frames(&tools, &write("gpu_subrip.mp4", &burnt));
    assert_eq!(plain.len(), 96, "every picture of the four seconds");
    assert_eq!(burnt.len(), 96, "every burnt picture");
    // 24 pictures a second: the cue shows on 24 to 71.
    for (index, (plain, burnt)) in plain.iter().zip(&burnt).enumerate() {
        let changed = plain
            .iter()
            .zip(burnt)
            .filter(|(plain, burnt)| plain.abs_diff(**burnt) > 24)
            .count();
        if (24..72).contains(&index) {
            assert!(changed > 100, "frame {index}: {changed} samples drawn");
        } else {
            assert!(changed < 20, "frame {index}: {changed} samples drawn");
        }
    }
}
