//! P16.5b: HLS segments transcoded on the GPU by `GpuTranscode`, each by
//! its own source and device as each request makes them, read back by
//! jellyfin-ffmpeg: every source picture once, each segment starting
//! with a keyframe where the playlist says, the audio copied, decoding
//! without errors and close to the source scaled. Skipped without a
//! Vulkan video device (unless `JF_REQUIRE_GPU`) or jellyfin-ffmpeg.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use jf_gpu::FrameRate;
use jf_gpu::GpuError;
use jf_gpu::H264EncodeSettings;
use jf_gpu::RateControl;
use jf_gpu::VideoDevice;
use jf_media::SegmentPlan;
use jf_media::colour_codes::ColourCodes;
use jf_media::gpu_encode_settings;
use jf_media::gpu_transcode::GpuTranscode;
use jf_media::source_demuxer::SourceDemuxer;
use jf_probe::ProbeResult;

/// A source clip and the segment length it is cut into.
#[derive(Clone, Copy)]
struct Clip {
    name: &'static str,
    segment_ms: i32,
}

/// H.264 with B-frames and closed GOPs, cut away from its keyframes
/// (0 s and 2 s).
const H264_CLIP: Clip = Clip {
    name: "gpu_h264_aac.mp4",
    segment_ms: 1500,
};
/// 8-bit HEVC with open GOPs, cut at its CRA keyframe (2 s): the first
/// segment ends there, with pictures the keyframe leads, and the second
/// starts there, without them.
const HEVC_CLIP: Clip = Clip {
    name: "gpu_hevc_aac.mp4",
    segment_ms: 2000,
};
/// 10-bit HEVC.
const HEVC_10_BIT_CLIP: Clip = Clip {
    name: "gpu_hevc10_aac.mp4",
    segment_ms: 1500,
};
/// Video and audio.
const STREAMS: [usize; 2] = [0, 1];
const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;
const TICKS_PER_SECOND: i64 = 10_000_000;

fn video_device() -> Option<VideoDevice> {
    match VideoDevice::open() {
        Ok(device) => Some(device),
        Err(error @ (GpuError::NoLoader(_) | GpuError::NoVideoDevice)) => {
            assert!(
                std::env::var_os("JF_REQUIRE_GPU").is_none(),
                "JF_REQUIRE_GPU is set, but: {error}"
            );
            eprintln!("skipped: {error}");
            None
        }
        Err(error) => panic!("opening the device failed: {error}"),
    }
}

fn ffmpeg_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    dir.join("ffprobe").exists().then_some(dir)
}

/// The source with what each test needs.
struct Setup {
    /// The clip's file name.
    name: &'static str,
    device: VideoDevice,
    tools: PathBuf,
    clip: PathBuf,
    probe: ProbeResult,
    plan: SegmentPlan,
    settings: H264EncodeSettings,
}

fn setup(source: Clip) -> Option<Setup> {
    let device = video_device()?;
    if !device.can_encode() {
        assert!(
            std::env::var_os("JF_REQUIRE_GPU").is_none(),
            "JF_REQUIRE_GPU is set, but the device cannot encode H.264"
        );
        return None;
    }
    let Some(tools) = ffmpeg_dir() else {
        eprintln!("jellyfin-ffmpeg not found; GPU segments not read back");
        return None;
    };
    let clip = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(source.name);
    let probe = jf_probe::probe_file(&clip).expect("probe");
    let plan = SegmentPlan::equal_lengths(source.segment_ms, 4 * TICKS_PER_SECOND).expect("plan");
    let video = &probe.streams[STREAMS[0]];
    let settings = H264EncodeSettings {
        width: WIDTH,
        height: HEIGHT,
        frame_rate: FrameRate {
            numerator: 24,
            denominator: 1,
        },
        keyframe_interval: 240,
        rate_control: RateControl::VariableBitrate {
            average_bits_per_second: 1_000_000,
            max_bits_per_second: 1_000_000,
        },
        colour: gpu_encode_settings::video_colour(ColourCodes::from_stream(video)),
    };
    Some(Setup {
        name: source.name,
        device,
        tools,
        clip,
        probe,
        plan,
        settings,
    })
}

impl Setup {
    fn open(&self) -> GpuTranscode {
        GpuTranscode::open(
            &self.clip,
            &self.probe,
            &STREAMS,
            self.settings,
            &self.device,
        )
        .expect("the GPU takes the clip")
    }

    /// Writes `data` to a file named after the clip and `suffix`.
    fn write(&self, suffix: &str, data: &[u8]) -> PathBuf {
        let path =
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{}.{suffix}", self.name));
        std::fs::write(&path, data).expect("write");
        path
    }
}

/// What ffprobe printed.
struct FfprobeOutput {
    /// Its csv lines.
    lines: Vec<String>,
    /// What it reported on stderr.
    errors: String,
}

/// ffprobe's output for `path` with `arguments`.
fn ffprobe(tools: &Path, path: &Path, arguments: &[&str]) -> FfprobeOutput {
    let output = Command::new(tools.join("ffprobe"))
        .args(["-v", "error"])
        .args(arguments)
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    let lines = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_end_matches(',').to_owned())
        .collect();
    FfprobeOutput {
        lines,
        errors: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The file's packets as `stream,pts,flags` lines.
fn packets(tools: &Path, path: &Path) -> Vec<String> {
    let FfprobeOutput { lines, errors } = ffprobe(
        tools,
        path,
        &["-show_entries", "packet=stream_index,pts,flags"],
    );
    assert!(errors.is_empty(), "ffprobe reported\n{errors}");
    lines
}

/// The source's presentation times of `stream`, sorted.
fn source_times(clip: &Path, stream: usize) -> Vec<i64> {
    let mut demuxer = SourceDemuxer::open(clip).expect("open");
    let mut times = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if packet.stream_index == stream {
            times.push(packet.pts.expect("pts"));
        }
    }
    times.sort_unstable();
    times
}

/// `stream`'s presentation times in `lines`, sorted.
fn times_of(lines: &[String], stream: usize) -> Vec<i64> {
    let prefix = format!("{stream},");
    let mut times = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let pts = rest.split(',').next().expect("pts");
            times.push(pts.parse::<i64>().expect("number"));
        }
    }
    times.sort_unstable();
    times
}

/// The average luma PSNR of `path`'s video against the source scaled to
/// its size, as ffmpeg measures it.
fn luma_psnr(setup: &Setup, path: &Path) -> f64 {
    let output = Command::new(setup.tools.join("ffmpeg"))
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .arg("-i")
        .arg(&setup.clip)
        .args([
            "-lavfi",
            &format!("[1:v]scale={WIDTH}:{HEIGHT}:flags=bicubic[reference];[0:v][reference]psnr"),
            "-f",
            "null",
            "-",
        ])
        .output()
        .expect("ffmpeg runs");
    let log = String::from_utf8_lossy(&output.stderr);
    let summary = log
        .lines()
        .find(|line| line.contains("PSNR y:"))
        .unwrap_or_else(|| panic!("no PSNR in\n{log}"));
    let value = summary
        .split("PSNR y:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a luma value");
    value.parse::<f64>().expect("a number")
}

/// Segment `index` (after the init segment in `alone`) starts with a
/// keyframe at its `runtimeTicks`, `start_ticks`, or within a frame
/// after (the first picture shown there).
fn check_start(setup: &Setup, index: usize, alone: &[u8], start_ticks: i64) {
    /// The clip's video time base, 1/12288.
    const TIME_BASE: i64 = 12_288;
    let path = setup.write(&format!("{index}.mp4"), alone);
    let lines = packets(&setup.tools, &path);
    let first = lines
        .iter()
        .find(|line| line.starts_with("0,"))
        .expect("video in the segment");
    let mut fields = first.split(',').skip(1);
    let pts: i64 = fields.next().expect("pts").parse().expect("number");
    assert!(
        fields.next().expect("flags").starts_with('K'),
        "segment {index} starts with a keyframe"
    );
    let ticks = pts * TICKS_PER_SECOND / TIME_BASE;
    let frame = TICKS_PER_SECOND / 24;
    assert!(
        ticks >= start_ticks && ticks < start_ticks + frame,
        "segment {index} starts at {ticks}, its runtimeTicks are {start_ticks}"
    );
}

/// fMP4 segments of `clip`: every picture once, each segment starting
/// with a keyframe where the playlist says, the audio copied, decoding
/// without errors and close to the source.
fn check_fmp4_segments(clip: Clip) {
    let Some(setup) = setup(clip) else {
        return;
    };
    let init = setup.open().init_segment();
    let mut whole = init.clone();
    let mut start_ticks = 0;
    for (index, length) in setup.plan.lengths().iter().enumerate() {
        let segment = setup
            .open()
            .media_segment(&setup.device, &setup.plan, index)
            .expect("the segment transcodes");
        let mut alone = init.clone();
        alone.extend_from_slice(&segment);
        check_start(&setup, index, &alone, start_ticks);
        whole.extend_from_slice(&segment);
        start_ticks += length;
    }
    let path = setup.write("segments.mp4", &whole);
    let lines = packets(&setup.tools, &path);
    assert_eq!(
        times_of(&lines, 0),
        source_times(&setup.clip, STREAMS[0]),
        "every picture once"
    );
    assert_eq!(
        times_of(&lines, 1),
        source_times(&setup.clip, STREAMS[1]),
        "the audio copied"
    );
    let sizes = ffprobe(
        &setup.tools,
        &path,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
        ],
    );
    assert_eq!(
        sizes.lines,
        [format!("{WIDTH},{HEIGHT}")],
        "the output size"
    );
    let decoding = ffprobe(&setup.tools, &path, &["-show_entries", "frame=pts"]).errors;
    assert!(decoding.is_empty(), "decoding reported\n{decoding}");
    let psnr = luma_psnr(&setup, &path);
    assert!(psnr > 35.0, "luma PSNR {psnr:.2} dB");
}

/// MPEG-TS segments of `clip`: each decodes alone, every picture once.
fn check_ts_segments(clip: Clip) {
    let Some(setup) = setup(clip) else {
        return;
    };
    let mut whole = Vec::new();
    for index in 0..setup.plan.lengths().len() {
        let segment = setup
            .open()
            .ts_segment(&setup.device, &setup.plan, index)
            .expect("the segment transcodes");
        let path = setup.write(&format!("{index}.ts"), &segment);
        let decoding = ffprobe(&setup.tools, &path, &["-show_entries", "frame=pts"]).errors;
        assert!(
            decoding.is_empty(),
            "segment {index}: decoding reported\n{decoding}"
        );
        whole.extend_from_slice(&segment);
    }
    let path = setup.write("segments.ts", &whole);
    let lines = packets(&setup.tools, &path);
    let source = source_times(&setup.clip, STREAMS[0]);
    assert_eq!(
        times_of(&lines, 0).len(),
        source.len(),
        "every picture once"
    );
    let decoding = ffprobe(&setup.tools, &path, &["-show_entries", "frame=pts"]).errors;
    assert!(decoding.is_empty(), "decoding reported\n{decoding}");
}

#[test]
fn h264_fmp4_segments_carry_every_picture_from_keyframes() {
    check_fmp4_segments(H264_CLIP);
}

#[test]
fn h264_ts_segments_decode_from_each_start() {
    check_ts_segments(H264_CLIP);
}

#[test]
fn hevc_open_gop_fmp4_segments_carry_every_picture() {
    check_fmp4_segments(HEVC_CLIP);
}

#[test]
fn hevc_open_gop_ts_segments_decode_from_each_start() {
    check_ts_segments(HEVC_CLIP);
}

#[test]
fn hevc_10_bit_fmp4_segments_carry_every_picture() {
    check_fmp4_segments(HEVC_10_BIT_CLIP);
}
