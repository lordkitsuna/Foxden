//! P12.4b1: picture subtitles burnt into HLS transcodes, from the file
//! (`testdata/media/pgs_subs.mkv`) and from a `.sup` sidecar beside it
//! (real jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use jf_db::ItemMedia;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use sqlx::PgPool;
use tower::ServiceExt;

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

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

/// Heat as `pgs_subs.mkv` (H.264 and PGS, 2 s) copied to `folder` with
/// `pgs_subs.1.sup` beside it.
async fn store_with_sidecar(f: &Fixture, folder: &Path) {
    let video = folder.join("heat.mkv");
    std::fs::copy(media("pgs_subs.mkv"), &video).expect("copy");
    let sidecar = folder.join("heat.en.sup");
    std::fs::copy(media("pgs_subs.1.sup"), &sidecar).expect("copy");
    let mut subtitle = jf_core::MediaStream::new(0, jf_core::MediaStreamType::Subtitle);
    subtitle.codec = Some("PGSSUB".to_owned());
    subtitle.path = Some(sidecar.to_string_lossy().into_owned());
    subtitle.is_external = true;
    subtitle.video.width = Some(64);
    subtitle.video.height = Some(36);
    store_with(f, &video, subtitle).await;
}

/// Heat as the file at `video` with `sidecar` stored as a scan stores
/// one: numbered 0, the file's own streams after it.
async fn store_with(f: &Fixture, video: &Path, sidecar: jf_core::MediaStream) {
    common::store_as_heat(f, video).await;
    let probe = jf_probe::probe_file(video).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path: video,
    };
    let mut streams = jf_probe::media_info(&probe, &file).streams;
    for stream in &mut streams {
        stream.index += 1;
    }
    streams.insert(0, sidecar);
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

/// The video of playback `session` with `extra` in its query, every
/// segment joined, written to `folder`.
async fn played(f: &Fixture, session: &str, extra: &str, folder: &Path) -> PathBuf {
    let id = f.heat.id;
    let source = id.as_uuid().simple();
    let query = format!(
        "MediaSourceId={source}&DeviceId=d&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&VideoBitrate=1000000&SegmentContainer=ts&SegmentLength=1{extra}"
    );
    let (status, master) = fetch(f, &format!("/Videos/{id}/master.m3u8?{query}")).await;
    assert_eq!(status, StatusCode::OK, "master");
    let master = String::from_utf8(master).expect("text");
    let variant = master
        .lines()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let (status, playlist) = fetch(f, &format!("/Videos/{id}/{variant}")).await;
    assert_eq!(status, StatusCode::OK, "variant");
    let mut joined = Vec::new();
    for line in String::from_utf8(playlist).expect("text").lines() {
        if line.starts_with("hls1/") {
            let (status, bytes) = fetch(f, &format!("/Videos/{id}/{line}")).await;
            assert_eq!(status, StatusCode::OK, "{line}");
            joined.extend(bytes);
        }
    }
    let path = folder.join(format!("{session}.ts"));
    std::fs::write(&path, joined).expect("write");
    path
}

/// For each frame of `burnt`, whether a subtitle is drawn on it: its
/// PSNR against the same frame of `plain` is low (encoding alone stays
/// far above 30 dB on this clip).
fn drawn_frames(burnt: &Path, plain: &Path) -> Vec<bool> {
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg").ffmpeg;
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(burnt)
        .arg("-i")
        .arg(plain)
        .args(["-lavfi", "[0:v][1:v]psnr=stats_file=-", "-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let value = line
                .split(' ')
                .find_map(|field| field.strip_prefix("psnr_avg:"))?;
            Some(value == "inf" || value.parse::<f64>().is_ok_and(|psnr| psnr < 30.0))
        })
        .collect()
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
async fn picture_subtitles_are_burnt_in(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    store_with_sidecar(&f, temp.path()).await;
    let plain = played(&f, "plain", "", temp.path()).await;
    let embedded = played(
        &f,
        "embedded",
        "&SubtitleStreamIndex=2&SubtitleMethod=Encode",
        temp.path(),
    )
    .await;
    let sidecar = played(
        &f,
        "sidecar",
        "&SubtitleStreamIndex=0&SubtitleMethod=Encode",
        temp.path(),
    )
    .await;
    let from_file = drawn_frames(&embedded, &plain);
    let from_sidecar = drawn_frames(&sidecar, &plain);
    // 2 s at 12 fps (the comparison may repeat the last frame).
    assert!((24..=25).contains(&from_file.len()), "{from_file:?}");
    // Only frames up to 1.5 s are judged: with 14 or more cores, ffmpeg's
    // frame-threaded decoder lags most of this short clip behind the
    // demuxer, and once the subtitle stream has ended the last picture
    // stays to the end (jellyfin-ffmpeg 7.1.4, Jellyfin's arguments too).
    let judged = |frames: &[bool]| frames[..18].to_vec();
    let (from_file, from_sidecar) = (judged(&from_file), judged(&from_sidecar));
    let count = |frames: &[bool]| frames.iter().filter(|drawn| **drawn).count();
    assert!(
        (6..=16).contains(&count(&from_file)),
        "drawn while its events show (0-0.5 s and 0.8-1.4 s): {from_file:?}"
    );
    // The same PGS, but for a frame around each event edge: the sidecar's
    // 90 kHz times and Matroska's milliseconds round differently.
    let alike = from_file
        .iter()
        .zip(&from_sidecar)
        .filter(|(a, b)| a == b)
        .count();
    // A frame at each of the four event edges at most.
    assert!(
        alike + 4 >= from_file.len(),
        "{from_file:?} against {from_sidecar:?}"
    );

    let commands = logged_commands(&f);
    assert!(
        commands.contains("-map -0:0 -codec:v:0 libx264")
            && commands.contains(
                "-filter_complex [0:1]scale,scale=64:36:fast_bilinear[sub];[0:0]setparams="
            )
            && commands.contains("[main][sub]overlay=eof_action=pass:repeatlast=0"),
        "embedded: {commands}"
    );
    assert!(
        commands.contains("-canvas_size 64x36 -i file:")
            && commands.contains("-map 1:0 -sn")
            && commands.contains("-filter_complex [1:0]scale,scale=64:36:fast_bilinear[sub]"),
        "sidecar: {commands}"
    );
}

/// `ass_vtt_subs.mkv` (H.264, ASS and WebVTT, 2 s) with `font.ttf`
/// attached, in `folder`.
fn with_font(folder: &Path, font: &[u8]) -> PathBuf {
    let font_path = folder.join("font.ttf");
    std::fs::write(&font_path, font).expect("font");
    let path = folder.join("styled.mkv");
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg").ffmpeg;
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(media("ass_vtt_subs.mkv"))
        .arg("-attach")
        .arg(&font_path)
        .args([
            "-metadata:s:t",
            "mimetype=application/x-truetype-font",
            "-map",
            "0",
            "-c",
            "copy",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn embedded_text_subtitles_are_burnt_in_with_their_fonts(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let font = b"a font, as far as extraction goes";
    common::store_as_heat(&f, &with_font(temp.path(), font)).await;
    let plain = played(&f, "plain", "", temp.path()).await;
    let ass = played(
        &f,
        "ass",
        "&SubtitleStreamIndex=1&SubtitleMethod=Encode",
        temp.path(),
    )
    .await;
    let drawn = drawn_frames(&ass, &plain);
    assert!(
        drawn.iter().any(|drawn| *drawn),
        "the ASS track is drawn: {drawn:?}"
    );

    let id = uuid::Uuid::parse_str(&f.heat.id.as_uuid().simple().to_string()).expect("id");
    let hyphenated = id.hyphenated().to_string();
    let fonts = f
        .data_path
        .join("attachments")
        .join(&hyphenated[..2])
        .join(&hyphenated);
    assert_eq!(
        std::fs::read(fonts.join("font.ttf")).expect("extracted"),
        font
    );
    let commands = logged_commands(&f);
    let cached = f
        .data_path
        .join("subtitles")
        .join(&hyphenated[..2])
        .join(&hyphenated)
        .join("1.ass");
    assert!(
        commands.contains(&format!(
            ",format=yuv420p,subtitles=f='{}':fontsdir='{}' ",
            cached.display(),
            fonts.display()
        )),
        "{commands}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn sidecar_text_subtitles_keep_their_character_set(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let video = temp.path().join("heat.mkv");
    std::fs::copy(media("h264_aac_subs.mkv"), &video).expect("copy");
    // Windows-1252: "Été" and "très" are not UTF-8.
    let sidecar = temp.path().join("heat.fr.srt");
    let text =
        b"1\r\n00:00:00,000 --> 00:00:01,900\r\n\xC9t\xE9, tr\xE8s chaud, \xE0 la for\xEAt\r\n";
    std::fs::write(&sidecar, text).expect("srt");
    let mut subtitle = jf_core::MediaStream::new(0, jf_core::MediaStreamType::Subtitle);
    subtitle.codec = Some("subrip".to_owned());
    subtitle.language = Some("fre".to_owned());
    subtitle.path = Some(sidecar.to_string_lossy().into_owned());
    subtitle.is_external = true;
    store_with(&f, &video, subtitle).await;
    let plain = played(&f, "plain", "", temp.path()).await;
    let burnt = played(
        &f,
        "srt",
        "&SubtitleStreamIndex=0&SubtitleMethod=Encode",
        temp.path(),
    )
    .await;
    let embedded = played(
        &f,
        "embedded",
        "&SubtitleStreamIndex=3&SubtitleMethod=Encode",
        temp.path(),
    )
    .await;
    assert!(
        drawn_frames(&burnt, &plain).iter().any(|drawn| *drawn),
        "the sidecar is drawn"
    );
    assert!(
        drawn_frames(&embedded, &plain).iter().any(|drawn| *drawn),
        "the embedded SRT is drawn"
    );
    let commands = logged_commands(&f);
    assert!(
        commands.contains(&format!(
            "subtitles=f='{}':charenc=windows-1252:fontsdir='",
            sidecar.display()
        )),
        "{commands}"
    );
}
