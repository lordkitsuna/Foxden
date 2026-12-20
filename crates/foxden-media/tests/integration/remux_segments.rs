//! HLS segments made by `RemuxSource`, each by its own source as each
//! request makes it, read back by jellyfin-ffmpeg: init plus every
//! segment demux to the source's packets (pts, sizes, CRC-32) and decode
//! without errors, and each segment starts where the playlist says
//! (`runtimeTicks`). Skipped without jellyfin-ffmpeg (`JELLYFIN_FFMPEG_DIR`).

use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_media::RemuxSource;
use foxden_media::SegmentPlan;
use foxden_media::source_demuxer::SourceDemuxer;
use foxden_media::video_sample_entry::DolbyVisionSignal;
use foxden_probe::ProbeResult;

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

fn ffmpeg_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    dir.join("ffprobe").exists().then_some(dir)
}

/// CRC-32 (IEEE, as ffmpeg's `CRC32` hash prints it).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn ffprobe(tools: &Path, path: &Path, entries: &str) -> (Vec<String>, String) {
    let output = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-show_entries",
            entries,
            "-show_data_hash",
            "CRC32",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    let lines = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_end_matches(',').to_owned())
        .collect();
    (lines, String::from_utf8_lossy(&output.stderr).into_owned())
}

/// The selected streams' packets as ffprobe will print them, track order.
fn source_packets(clip: &Path, streams: &[usize]) -> Vec<String> {
    let mut demuxer = SourceDemuxer::open(clip).expect("open");
    let mut lines = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if let Some(track) = streams
            .iter()
            .position(|stream| *stream == packet.stream_index)
        {
            let pts = packet.pts.expect("pts");
            lines.push(format!(
                "{track},{pts},{},CRC32:{:08x}",
                packet.data.len(),
                crc32(&packet.data)
            ));
        }
    }
    lines.sort();
    lines
}

/// How segments are planned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Planning {
    /// At keyframes, as for stored keyframes.
    Keyframes,
    /// Equal lengths, as without them (video cut at the next keyframe).
    Equal,
}

/// The plan Jellyfin would make for segments of `desired_ms`.
fn plan(probe: &ProbeResult, desired_ms: i32, planning: Planning) -> SegmentPlan {
    match probe
        .keyframes
        .as_ref()
        .filter(|_| planning == Planning::Keyframes)
    {
        Some(keyframes) => SegmentPlan::from_keyframes(keyframes, desired_ms),
        None => {
            let seconds: f64 = probe
                .format
                .duration
                .as_deref()
                .expect("duration")
                .parse()
                .expect("seconds");
            #[expect(clippy::cast_possible_truncation, reason = "a short clip")]
            let ticks = (seconds * 1e7).round() as i64;
            SegmentPlan::equal_lengths(desired_ms, ticks).expect("plan")
        }
    }
}

/// A remux source copying `streams`.
fn open_copy(clip: &Path, probe: &ProbeResult, streams: &[usize]) -> RemuxSource {
    RemuxSource::open(clip, probe, streams, DolbyVisionSignal::Keep, None).expect("remux source")
}

fn check(name: &str, streams: &[usize], desired_ms: i32, planning: Planning) {
    let Some(tools) = ffmpeg_dir() else {
        eprintln!("jellyfin-ffmpeg not found; {name} not read back");
        return;
    };
    let clip = media_dir().join(name);
    let probe = foxden_probe::probe_file(&clip).expect("probe");
    let plan = plan(&probe, desired_ms, planning);
    let open = || open_copy(&clip, &probe, streams);
    // Tests run in parallel and several read the same clip: files of
    // their own for each plan.
    let planned = match planning {
        Planning::Keyframes => "keyframes",
        Planning::Equal => "equal",
    };
    let stem = format!("{name}.{planned}-{desired_ms}");
    let init = open().init_segment();
    let mut whole = init.clone();
    let mut start_ticks = 0;
    for (index, length) in plan.lengths().iter().enumerate() {
        let segment = open().media_segment(&plan, index).expect("segment");
        whole.extend_from_slice(&segment);
        if planning == Planning::Keyframes && index > 0 {
            let mut alone = init.clone();
            alone.extend_from_slice(&segment);
            let path =
                PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{stem}.{index}.mp4"));
            std::fs::write(&path, alone).expect("write");
            let (lines, _) = ffprobe(&tools, &path, "packet=stream_index,pts,flags");
            let first = lines
                .iter()
                .find(|line| line.starts_with("0,"))
                .expect("video in the segment");
            let pts: i64 = first
                .split(',')
                .nth(1)
                .expect("pts")
                .parse()
                .expect("number");
            let time_base = probe.streams[streams[0]]
                .time_base
                .clone()
                .expect("time base");
            let (numerator, denominator) = time_base.split_once('/').expect("fraction");
            let ticks = pts * numerator.parse::<i64>().expect("num") * 10_000_000
                / denominator.parse::<i64>().expect("den");
            assert_eq!(
                ticks, start_ticks,
                "{name}: segment {index} starts at its runtimeTicks"
            );
        }
        start_ticks += length;
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{stem}.segments.mp4"));
    std::fs::write(&path, &whole).expect("write");
    let (mut lines, errors) = ffprobe(&tools, &path, "packet=stream_index,pts,size,data_hash");
    assert!(errors.is_empty(), "{name}: ffprobe reported\n{errors}");
    lines.sort();
    assert_eq!(
        lines,
        source_packets(&clip, streams),
        "{name}: packets read back"
    );
    let (_, decoding) = ffprobe(&tools, &path, "frame=pts");
    assert!(decoding.is_empty(), "{name}: decoding reported\n{decoding}");
    let _ = File::open(&path).expect("written");
}

#[test]
fn keyframe_segments_line_up() {
    check("keyframes_cues.mkv", &[0], 2000, Planning::Keyframes);
    check("keyframes_no_cues.mkv", &[0], 2000, Planning::Keyframes);
    check("keyframes_bframes.mp4", &[0], 2000, Planning::Keyframes);
    check("h264_aac_subs.mkv", &[0, 1], 1000, Planning::Keyframes);
    check("h264_aac.mp4", &[0, 1], 1000, Planning::Keyframes);
}

#[test]
fn other_codecs_package() {
    check("hevc_ac3_flac.mkv", &[0, 1], 1000, Planning::Keyframes);
    check("hevc_ac3_flac.mkv", &[0, 2], 1000, Planning::Keyframes);
    check("av1_10bit_pq.mkv", &[0], 1000, Planning::Keyframes);
    check("vp9_opus.webm", &[0, 1], 1000, Planning::Keyframes);
    check("hevc_main10_pq.mkv", &[0], 1000, Planning::Keyframes);
}

/// Without keyframes the plan has equal segments; video is cut at the
/// first keyframe after each boundary and nothing is lost or repeated.
#[test]
fn equal_segments_lose_nothing() {
    check("keyframes_cues.mkv", &[0], 3000, Planning::Equal);
    check("keyframes_bframes.mp4", &[0], 1000, Planning::Equal);
    check("h264_aac_subs.mkv", &[0, 1], 700, Planning::Equal);
}

#[test]
fn audio_only_sources_package() {
    for name in [
        "eac3_stereo.mka",
        "alac_stereo.mka",
        "mp3_stereo.mka",
        "aac_stereo.mka",
        "opus_51.mka",
    ] {
        check(name, &[0], 700, Planning::Equal);
    }
}

/// A source time at 90 kHz plus the TS segments' 1.4 s.
fn ts_time(time: i64, time_base: &str) -> i64 {
    let (numerator, denominator) = time_base.split_once('/').expect("fraction");
    let numerator: i128 = numerator.parse().expect("num");
    let denominator: i128 = denominator.parse().expect("den");
    i64::try_from(i128::from(time) * numerator * 90_000 / denominator).expect("fits") + 126_000
}

/// The selected streams' packets as "track,pts" in TS time, sorted.
fn source_ts_times(clip: &Path, probe: &ProbeResult, streams: &[usize]) -> Vec<String> {
    let mut demuxer = SourceDemuxer::open(clip).expect("open");
    let mut lines = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if let Some(track) = streams
            .iter()
            .position(|stream| *stream == packet.stream_index)
        {
            let time_base = probe.streams[packet.stream_index]
                .time_base
                .clone()
                .expect("time base");
            lines.push(format!(
                "{track},{}",
                ts_time(packet.pts.expect("pts"), &time_base)
            ));
        }
    }
    lines.sort();
    lines
}

/// MPEG-TS segments, each made on its own, read back: every frame at its
/// time, decodable, each keyframe segment starting at its runtimeTicks.
fn check_ts(name: &str, streams: &[usize], desired_ms: i32) {
    let Some(tools) = ffmpeg_dir() else {
        eprintln!("jellyfin-ffmpeg not found; {name} not read back");
        return;
    };
    let clip = media_dir().join(name);
    let probe = foxden_probe::probe_file(&clip).expect("probe");
    let plan = plan(&probe, desired_ms, Planning::Keyframes);
    let mut whole = Vec::new();
    let mut start_ticks = 0;
    for (index, length) in plan.lengths().iter().enumerate() {
        let mut source = RemuxSource::open(&clip, &probe, streams, DolbyVisionSignal::Keep, None)
            .expect("remux source");
        let segment = source.ts_segment(&plan, index).expect("segment");
        assert_eq!(segment.len() % 188, 0, "{name}: whole TS packets");
        if probe.keyframes.is_some() && index > 0 {
            let path =
                PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.{index}.ts"));
            std::fs::write(&path, &segment).expect("write");
            let (lines, errors) = ffprobe(&tools, &path, "packet=stream_index,pts");
            assert!(errors.is_empty(), "{name} segment {index}: {errors}");
            let first = lines
                .iter()
                .find(|line| line.starts_with("0,"))
                .expect("video in the segment");
            let pts: i64 = first
                .split(',')
                .nth(1)
                .expect("pts")
                .parse()
                .expect("number");
            assert_eq!(
                (pts - 126_000) * 1000 / 9,
                start_ticks,
                "{name}: segment {index} starts at its runtimeTicks"
            );
        }
        whole.extend_from_slice(&segment);
        start_ticks += length;
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.segments.ts"));
    std::fs::write(&path, &whole).expect("write");
    let (mut lines, errors) = ffprobe(&tools, &path, "packet=stream_index,pts");
    assert!(errors.is_empty(), "{name}: ffprobe reported\n{errors}");
    lines.sort();
    assert_eq!(
        lines,
        source_ts_times(&clip, &probe, streams),
        "{name}: frames read back"
    );
    let (_, decoding) = ffprobe(&tools, &path, "frame=pts");
    assert!(decoding.is_empty(), "{name}: decoding reported\n{decoding}");
}

#[test]
fn ts_segments_line_up() {
    check_ts("keyframes_cues.mkv", &[0], 2000);
    check_ts("keyframes_bframes.mp4", &[0], 2000);
    check_ts("h264_aac_subs.mkv", &[0, 1], 1000);
    check_ts("h264_aac.mp4", &[0, 1], 1000);
    check_ts("hevc_ac3_flac.mkv", &[0, 1], 1000);
    check_ts("eac3_stereo.mka", &[0], 700);
    check_ts("mp3_stereo.mka", &[0], 700);
}

#[test]
fn ts_refuses_codecs_it_cannot_carry() {
    for (name, streams) in [
        ("vp9_opus.webm", [0]),
        ("av1_10bit_pq.mkv", [0]),
        ("hevc_ac3_flac.mkv", [2]),
    ] {
        let clip = media_dir().join(name);
        let probe = foxden_probe::probe_file(&clip).expect("probe");
        let plan = plan(&probe, 1000, Planning::Keyframes);
        let mut source = RemuxSource::open(&clip, &probe, &streams, DolbyVisionSignal::Keep, None)
            .expect("remux source");
        assert!(
            source.ts_segment(&plan, 0).is_err(),
            "{name} stream {streams:?}"
        );
    }
}
