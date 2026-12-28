//! `FfprobeRunner`: jellyfin-ffmpeg's ffprobe as the fallback probe
//! (ADR 0009); skipped when it is not installed here.
//!
//! No fixture in `testdata/media` is one the native probe leaves to
//! ffprobe (`scripts/gen-probe-fixtures.sh` makes only clips it reads,
//! and jellyfin-ffmpeg cannot encode DTS-HD, the common case), so the
//! transport stream test remuxes a repository fixture into a temporary
//! folder first.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

use foxden_core::MediaStreamType;
use foxden_core::VideoType;
use foxden_media::ffprobe_runner::FfprobeError;
use foxden_media::ffprobe_runner::FfprobeRunner;
use foxden_probe::ProbeError;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;

fn tools() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    (dir.join("ffmpeg").exists() && dir.join("ffprobe").exists()).then_some(dir)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

fn runner(tools: &Path) -> FfprobeRunner {
    FfprobeRunner::try_new(&tools.join("ffprobe")).expect("jellyfin-ffprobe runs")
}

/// The fields a probe of the same file gives whatever the ffprobe
/// version: per stream its codec, profile, channels, layout and
/// language.
fn stream_summary(probe: &ProbeResult) -> Vec<String> {
    let mut summary = Vec::new();
    for stream in &probe.streams {
        summary.push(format!(
            "{:?} {:?} {:?} {:?} {:?}",
            stream.codec_name,
            stream.profile,
            stream.channels,
            stream.channel_layout,
            stream.tags.get("language")
        ));
    }
    summary
}

#[test]
fn answers_read_like_the_oracles() {
    let Some(tools) = tools() else { return };
    let clip = fixture("hevc_ac3_eac3_subs.mp4");
    let probed = runner(&tools).probe(&clip).expect("ffprobe reads the clip");
    let oracle = std::fs::read(fixture("hevc_ac3_eac3_subs.ffprobe.json")).expect("oracle");
    let oracle = ProbeResult::from_ffprobe_json(&oracle).expect("oracle parses");
    assert_eq!(stream_summary(&probed), stream_summary(&oracle));
    assert_eq!(probed.format.duration, oracle.format.duration);
    assert_eq!(probed.format.format_name, oracle.format.format_name);
}

#[test]
fn transport_streams_are_probed_by_ffprobe() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let remux = dir.path().join("clip.ts");
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(fixture("h264_aac.mp4"))
        .args(["-map", "0:v", "-map", "0:a", "-c", "copy", "-f", "mpegts"])
        .arg(&remux)
        .stdin(Stdio::null())
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "remuxed: {status}");
    assert!(
        matches!(
            foxden_probe::probe_file(&remux),
            Err(ProbeError::Unsupported(_))
        ),
        "the native probe leaves MPEG-TS to ffprobe"
    );
    let probe = runner(&tools).probe(&remux).expect("ffprobe reads it");
    let codecs: Vec<Option<&str>> = probe
        .streams
        .iter()
        .map(|stream| stream.codec_name.as_deref())
        .collect();
    assert_eq!(codecs, [Some("h264"), Some("aac")]);
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: Some(VideoType::VideoFile),
        path: &remux,
    };
    let info = foxden_probe::media_info(&probe, &file);
    assert_eq!(info.container.as_deref(), Some("ts"));
    assert!(
        info.run_time_ticks
            .is_some_and(|ticks| (15_000_000..=25_000_000).contains(&ticks)),
        "about two seconds: {:?}",
        info.run_time_ticks
    );
    let video = info
        .streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Video)
        .expect("the video");
    assert!(
        video.video.width.is_some_and(|width| width > 0),
        "{video:?}"
    );
    let audio = info
        .streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Audio)
        .expect("the audio");
    assert!(
        audio.audio.channels.is_some_and(|channels| channels > 0),
        "{audio:?}"
    );
}

#[test]
fn broken_files_fail() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("broken.mkv");
    std::fs::write(&file, "not media").expect("write");
    let error = runner(&tools).probe(&file).expect_err("no media");
    assert!(
        matches!(error, FfprobeError::Failed { .. }),
        "ffprobe fails on it: {error}"
    );
}

#[test]
fn stalled_reads_time_out() {
    let Some(tools) = tools() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    // A named pipe no one writes to: opening it blocks for good.
    let pipe = dir.path().join("stalled.mkv");
    let made = Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        return;
    }
    let started = Instant::now();
    let error = runner(&tools)
        .with_timeout(Duration::from_millis(500))
        .probe(&pipe)
        .expect_err("it never answers");
    assert!(
        matches!(error, FfprobeError::TimedOut(_)),
        "timed out: {error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "killed at the limit: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_missing_ffprobe_is_refused() {
    let error =
        FfprobeRunner::try_new(Path::new("/nonexistent/ffprobe")).expect_err("no such program");
    assert!(
        matches!(error, FfprobeError::Spawn(_)),
        "it does not start: {error}"
    );
}
