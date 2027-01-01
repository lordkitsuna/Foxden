//! `/Audio/{itemId}/universal` transcodes end to end: progressive MP3 and
//! AAC, and an HLS master → variant → segment (real jellyfin-ffmpeg;
//! skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use sqlx::PgPool;
use tower::ServiceExt;

/// A 20 s 5.1 FLAC song in the movies library.
pub(crate) async fn flac_song(f: &Fixture, folder: &Path) -> Item {
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg");
    let path = folder.join("song.flac");
    let status = Command::new(&ffmpeg.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("sine=frequency=440:duration=20,pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0")
        .args(["-c:a", "flac"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the song is made");
    let probe = foxden_probe::probe_file(&path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Audio,
        video_type: None,
        path: &path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    let mut song = common::item(
        ItemKind::Audio,
        &path.to_string_lossy(),
        "Song",
        Some(&f.movies),
    );
    song.media_type = Some(MediaType::Audio);
    song.is_folder = false;
    song.run_time_ticks = info.run_time_ticks;
    song.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        total_bitrate: info.bitrate,
        ..FileData::default()
    });
    common::save_under(f, &song, &f.movies).await;
    let media = ItemMedia {
        item: song.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    song
}

async fn fetch(f: &Fixture, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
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

/// The distinct `codec,channels` of the streams in `bytes`.
pub(crate) fn probe(bytes: &[u8], folder: &Path, name: &str) -> String {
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

#[foxden_test_database::test]
async fn universal_transcodes(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let song = flac_song(&f, temp.path()).await;
    let base = format!(
        "/Audio/{}/universal?container=opus&deviceId=d&maxAudioChannels=2",
        song.id
    );

    for (codec, container, expected) in [("mp3", "mp3", "mp3,2"), ("aac", "aac", "aac,2")] {
        let uri = format!("{base}&audioCodec={codec}&transcodingContainer={container}");
        let (status, bytes) = fetch(&f, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            probe(&bytes, temp.path(), &format!("out.{container}")),
            expected,
            "{uri}"
        );
    }

    let uri = format!("{base}&audioCodec=aac&transcodingContainer=ts&transcodingProtocol=hls");
    let (status, master) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}");
    let master = String::from_utf8(master).expect("text");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    assert!(variant.contains("SegmentContainer=ts"), "{variant}");
    let (status, playlist) = fetch(&f, &format!("/Audio/{}/{variant}", song.id)).await;
    assert_eq!(status, StatusCode::OK, "{variant}");
    let playlist = String::from_utf8(playlist).expect("text");
    let segment = playlist
        .lines()
        .find(|line| line.starts_with("hls1/"))
        .expect("a segment");
    let (status, bytes) = fetch(&f, &format!("/Audio/{}/{segment}", song.id)).await;
    assert_eq!(status, StatusCode::OK, "{segment}");
    assert_eq!(probe(&bytes, temp.path(), "segment.ts"), "aac,2");
}

/// A video's sound alone (the web player's audio-only mode, P37.1):
/// progressive MP3 and HLS AAC with no video stream.
#[foxden_test_database::test]
async fn universal_audio_of_a_video_is_its_sound_alone(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let source = common::make_source(temp.path(), 12);
    common::store_as_heat(&f, &source).await;
    let base = format!(
        "/Audio/{}/universal?container=opus,mp3,aac&deviceId=d&maxAudioChannels=2",
        f.heat.id
    );
    let uri = format!("{base}&audioCodec=mp3&transcodingContainer=mp3");
    let (status, bytes) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}");
    assert_eq!(probe(&bytes, temp.path(), "out.mp3"), "mp3,2");

    let uri = format!("{base}&audioCodec=aac&transcodingContainer=ts&transcodingProtocol=hls");
    let (status, master) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}");
    let master = String::from_utf8(master).expect("text");
    assert!(master.contains("CODECS=\"mp4a.40.2\""), "{master}");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let (status, playlist) = fetch(&f, &format!("/Audio/{}/{variant}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{variant}");
    let playlist = String::from_utf8(playlist).expect("text");
    let segment = playlist
        .lines()
        .find(|line| line.starts_with("hls1/"))
        .expect("a segment");
    let (status, bytes) = fetch(&f, &format!("/Audio/{}/{segment}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{segment}");
    assert_eq!(probe(&bytes, temp.path(), "segment.ts"), "aac,2");
}

/// The address the web player's audio-only mode asks for (P37.2): the
/// HLS audio master of a video, fMP4 for its loader, the sound alone.
#[foxden_test_database::test]
async fn a_videos_audio_master_plays_its_sound_in_fmp4(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let source = common::make_source(temp.path(), 12);
    common::store_as_heat(&f, &source).await;
    let uri = format!(
        "/Audio/{}/master.m3u8?mediaSourceId={}&deviceId=d&playSessionId=p1\
         &audioCodec=aac&maxAudioChannels=2&transcodingMaxAudioChannels=2\
         &segmentContainer=mp4&audioStreamIndex=1",
        f.heat.id,
        f.heat.id.as_uuid().simple()
    );
    let (status, master) = fetch(&f, &uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}");
    let master = String::from_utf8(master).expect("text");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let (status, playlist) = fetch(&f, &format!("/Audio/{}/{variant}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{variant}");
    let playlist = String::from_utf8(playlist).expect("text");
    let init = playlist
        .lines()
        .find_map(|line| line.strip_prefix("#EXT-X-MAP:URI=\""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("an init segment");
    let segment = playlist
        .lines()
        .find(|line| line.starts_with("hls1/"))
        .expect("a segment");
    let (status, head) = fetch(&f, &format!("/Audio/{}/{init}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{init}");
    let (status, body) = fetch(&f, &format!("/Audio/{}/{segment}", f.heat.id)).await;
    assert_eq!(status, StatusCode::OK, "{segment}");
    let mut whole = head;
    whole.extend_from_slice(&body);
    assert_eq!(probe(&whole, temp.path(), "segment.mp4"), "aac,2");
}
