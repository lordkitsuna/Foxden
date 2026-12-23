//! P16.5b: HLS segments transcoded on the GPU by `GpuTranscode`, each by
//! its own source and device as each request makes them, read back by
//! jellyfin-ffmpeg: every source picture once, each segment starting
//! with a keyframe where the playlist says, the audio copied, decoding
//! without errors and close to the source scaled. Skipped without a
//! Vulkan video device (unless `FOXDEN_REQUIRE_GPU`) or jellyfin-ffmpeg.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_audio::AudioCodec;
use foxden_audio::SignalComparison;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_gpu::CodecDirection;
use foxden_gpu::EncodeSettings;
use foxden_gpu::Extent;
use foxden_gpu::FrameRate;
use foxden_gpu::GpuError;
use foxden_gpu::PlaceboStage;
use foxden_gpu::RateControl;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::VideoDevice;
use foxden_media::SegmentPlan;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::audio_segments::AudioPlan;
use foxden_media::audio_transcode::AudioTarget;
use foxden_media::colour_codes::ColourCodes;
use foxden_media::conformance_case;
use foxden_media::gpu_encode::GpuEncode;
use foxden_media::gpu_encode::GpuOutputCodec;
use foxden_media::gpu_encode_settings;
use foxden_media::gpu_transcode::GpuTranscode;
use foxden_media::gpu_transcode::Transcoding;
use foxden_media::source_demuxer::SourceDemuxer;
use foxden_probe::ProbeResult;

/// A source clip, the segment length it is cut into, and how its
/// pictures look once transcoded.
#[derive(Clone, Copy)]
struct Clip {
    name: &'static str,
    segment_ms: i32,
    reference: Reference,
    /// The codec the GPU encodes.
    output: GpuOutputCodec,
}

/// What a transcoded clip's pictures are compared with (scaled to the
/// output size).
#[derive(Clone, Copy)]
enum Reference {
    /// The source's pictures.
    Source,
    /// The source tone mapped to BT.709 (BT.2390) by ffmpeg's libplacebo
    /// filter, from an ffmpeg linked to the stage's libplacebo.
    ToneMapped,
}

/// H.264 with B-frames and closed GOPs, cut away from its keyframes
/// (0 s and 2 s).
const H264_CLIP: Clip = Clip {
    name: "gpu_h264_aac.mp4",
    segment_ms: 1500,
    reference: Reference::Source,
    output: GpuOutputCodec::H264,
};
/// 8-bit HEVC with open GOPs, cut at its CRA keyframe (2 s): the first
/// segment ends there, with pictures the keyframe leads, and the second
/// starts there, without them.
const HEVC_CLIP: Clip = Clip {
    name: "gpu_hevc_aac.mp4",
    segment_ms: 2000,
    reference: Reference::Source,
    output: GpuOutputCodec::H264,
};
/// 10-bit HEVC.
const HEVC_10_BIT_CLIP: Clip = Clip {
    name: "gpu_hevc10_aac.mp4",
    segment_ms: 1500,
    reference: Reference::Source,
    output: GpuOutputCodec::H264,
};
/// HDR10 HEVC (PQ, BT.2020, 1000 cd/m² mastering), tone mapped.
const HDR10_CLIP: Clip = Clip {
    name: "gpu_hevc_hdr10_aac.mp4",
    segment_ms: 1500,
    reference: Reference::ToneMapped,
    output: GpuOutputCodec::H264,
};
/// The HDR10 clip as Dolby Vision profile 8.1 (a dvvC record, no RPUs):
/// transcoded through its HDR10 base layer.
const DOLBY_VISION_CLIP: Clip = Clip {
    name: "gpu_hevc_dovi_p8_aac.mp4",
    segment_ms: 1500,
    reference: Reference::ToneMapped,
    output: GpuOutputCodec::H264,
};
/// AV1 (SVT-AV1, hidden alt-ref frames shown later).
const AV1_CLIP: Clip = Clip {
    name: "gpu_av1_aac.mp4",
    segment_ms: 1500,
    reference: Reference::Source,
    output: GpuOutputCodec::H264,
};
/// 10-bit HDR10 AV1, its mastering display and content light in
/// metadata OBUs, tone mapped.
const AV1_HDR10_CLIP: Clip = Clip {
    name: "gpu_av1_hdr10_aac.mp4",
    segment_ms: 1500,
    reference: Reference::ToneMapped,
    output: GpuOutputCodec::H264,
};
/// VP9 and Opus in WebM.
const VP9_CLIP: Clip = Clip {
    name: "gpu_vp9_opus.webm",
    segment_ms: 1500,
    reference: Reference::Source,
    output: GpuOutputCodec::H264,
};
/// The H.264 clip encoded to HEVC.
const H264_TO_HEVC_CLIP: Clip = Clip {
    output: GpuOutputCodec::Hevc,
    ..H264_CLIP
};
/// The HDR10 clip tone mapped and encoded to HEVC.
const HDR10_TO_HEVC_CLIP: Clip = Clip {
    output: GpuOutputCodec::Hevc,
    ..HDR10_CLIP
};
/// The H.264 clip encoded to AV1 (256x192: whole blocks of RADV's
/// 64x16 alignment).
const H264_TO_AV1_CLIP: Clip = Clip {
    output: GpuOutputCodec::Av1,
    ..H264_CLIP
};
/// The HDR10 clip tone mapped and encoded to AV1.
const HDR10_TO_AV1_CLIP: Clip = Clip {
    output: GpuOutputCodec::Av1,
    ..HDR10_CLIP
};

/// Video and audio.
const STREAMS: [usize; 2] = [0, 1];
const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;
const TICKS_PER_SECOND: i64 = 10_000_000;

fn video_device() -> Option<VideoDevice> {
    match VideoDevice::open() {
        Ok(device) => Some(device),
        Err(
            error @ (GpuError::NoLoader(_)
            | GpuError::NoVideoDevice
            | GpuError::VideoSwitchedOff { .. }),
        ) => {
            assert!(
                std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
                "FOXDEN_REQUIRE_GPU is set, but: {error}"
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
    output: GpuOutputCodec,
    device: VideoDevice,
    tools: PathBuf,
    clip: PathBuf,
    probe: ProbeResult,
    plan: SegmentPlan,
    encode: GpuEncode,
    reference: Reference,
}

fn setup(source: Clip) -> Option<Setup> {
    let device = video_device()?;
    let profile = source.output.profile();
    if !device
        .capabilities()
        .supports(CodecDirection::Encode, profile, Extent::new(WIDTH, HEIGHT))
    {
        assert!(
            std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
            "FOXDEN_REQUIRE_GPU is set, but the device cannot encode {profile}"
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
    let probe = foxden_probe::probe_file(&clip).expect("probe");
    let plan = SegmentPlan::equal_lengths(source.segment_ms, 4 * TICKS_PER_SECOND).expect("plan");
    let video = &probe.streams[STREAMS[0]];
    let source_colour = gpu_encode_settings::video_colour(ColourCodes::from_stream(video));
    let settings = EncodeSettings {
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
        colour: gpu_encode_settings::output_colour(source_colour),
        quality_level: 0,
    };
    let encode = GpuEncode {
        codec: source.output,
        settings,
        source_colour,
        // The reference (`luma_psnr`) tone maps with BT.2390 too.
        tone_mapping: ToneMapAlgorithm::Bt2390,
    };
    Some(Setup {
        name: source.name,
        output: source.output,
        reference: source.reference,
        device,
        tools,
        clip,
        probe,
        plan,
        encode,
    })
}

impl Setup {
    fn open(&self) -> GpuTranscode {
        self.open_with(None)
    }

    /// A transcode with the audio encoded as `audio` says (copied
    /// without).
    fn open_with(&self, audio: Option<&AudioPlan>) -> GpuTranscode {
        GpuTranscode::open(
            &self.clip,
            &self.probe,
            &STREAMS,
            Transcoding {
                encode: self.encode,
                burn_in: None,
                audio,
            },
            &self.device,
        )
        .expect("the GPU takes the clip")
    }

    /// Writes `data` to a file named after the clip, the output codec and
    /// `suffix`.
    fn write(&self, suffix: &str, data: &[u8]) -> PathBuf {
        let name = format!("{}.{}.{suffix}", self.name, self.output.as_str());
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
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

/// The average luma PSNR of `path`'s video against the clip's reference
/// at its size, as ffmpeg measures it; `None` when no ffmpeg can make the
/// reference.
fn luma_psnr(setup: &Setup, path: &Path) -> Option<f64> {
    let (ffmpeg, devices, reference) = match setup.reference {
        Reference::Source => (
            setup.tools.join("ffmpeg"),
            Vec::new(),
            format!("[1:v]scale={WIDTH}:{HEIGHT}:flags=bicubic[reference]"),
        ),
        Reference::ToneMapped => (
            placebo_ffmpeg()?,
            vec!["-init_hw_device", "vulkan=vk", "-filter_hw_device", "vk"],
            format!(
                "[1:v]hwupload,libplacebo=w={WIDTH}:h={HEIGHT}:format=yuv420p:tonemapping=bt.2390:peak_detect=0:color_primaries=bt709:color_trc=bt709:colorspace=bt709,hwdownload,format=yuv420p[reference]"
            ),
        ),
    };
    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args(devices)
        .arg("-i")
        .arg(&setup.clip)
        .args([
            "-lavfi",
            &format!("{reference};[0:v][reference]psnr"),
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
    Some(value.parse::<f64>().expect("a number"))
}

/// An ffmpeg linked to the libplacebo the stage uses (`PLACEBO_FFMPEG`,
/// else `ffmpeg` on `PATH`): how libplacebo tone maps changes between
/// versions, and jellyfin-ffmpeg carries its own (ADR 0050).
fn placebo_ffmpeg() -> Option<PathBuf> {
    let candidate = std::env::var_os("PLACEBO_FFMPEG")
        .map(PathBuf::from)
        .or_else(|| {
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path)
                .map(|directory| directory.join("ffmpeg"))
                .find(|file| file.is_file())
        })?;
    let linked = Command::new("ldd").arg(&candidate).output().ok()?;
    let library = format!("libplacebo.so.{} ", PlaceboStage::LIBRARY_API_VERSION);
    if String::from_utf8_lossy(&linked.stdout).contains(&library) {
        Some(candidate)
    } else {
        eprintln!(
            "{} does not link {library}: the tone mapped pictures are not compared",
            candidate.display()
        );
        None
    }
}

/// Segment `index` (after the init segment in `alone`) starts with a
/// keyframe at its `runtimeTicks`, `start_ticks`, or within a frame
/// after (the first picture shown there).
fn check_start(setup: &Setup, index: usize, alone: &[u8], start_ticks: i64) {
    // The segments keep the source's video time base (1/12288 in the MP4
    // clips, 1/1000 in Matroska).
    let time_base: i64 = setup.probe.streams[0]
        .time_base
        .as_deref()
        .and_then(|base| base.strip_prefix("1/"))
        .and_then(|denominator| denominator.parse().ok())
        .expect("the video's time base");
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
    let ticks = pts * TICKS_PER_SECOND / time_base;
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
            "stream=codec_name,codec_tag_string,width,height",
        ],
    );
    let tag = match setup.output {
        GpuOutputCodec::H264 => "avc1",
        GpuOutputCodec::Hevc => "hvc1",
        GpuOutputCodec::Av1 => "av01",
    };
    assert_eq!(
        sizes.lines,
        [format!("{},{tag},{WIDTH},{HEIGHT}", setup.output.as_str())],
        "the output codec and size"
    );
    let decoding = ffprobe(&setup.tools, &path, &["-show_entries", "frame=pts"]).errors;
    assert!(decoding.is_empty(), "decoding reported\n{decoding}");
    check_pictures(&setup, &path);
}

/// The transcoded pictures in `path` look like the clip's reference, in
/// BT.709 when tone mapped.
fn check_pictures(setup: &Setup, path: &Path) {
    if let Some(psnr) = luma_psnr(setup, path) {
        let floor = match setup.reference {
            Reference::Source => 35.0,
            // libplacebo against libplacebo: scaling and dithering
            // differ, and the encode loses some.
            Reference::ToneMapped => 33.0,
        };
        assert!(
            psnr > floor,
            "{}: luma PSNR {psnr:.2} dB, want more than {floor}",
            setup.name
        );
    }
    if let Reference::ToneMapped = setup.reference {
        let colours = ffprobe(
            &setup.tools,
            path,
            &[
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=color_primaries,color_transfer,color_space",
            ],
        );
        assert_eq!(colours.lines, ["bt709,bt709,bt709"], "SDR BT.709 out");
    }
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

/// The worst channel's SNR.
fn worst_channel(comparison: &SignalComparison) -> f64 {
    comparison
        .channel_snr_db
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn h264_fmp4_segments_carry_natively_encoded_audio() {
    let Some(setup) = setup(H264_CLIP) else {
        return;
    };
    let mut stored = MediaStream::new(1, MediaStreamType::Audio);
    stored.audio.channel_layout = Some("stereo".to_owned());
    stored.audio.channels = Some(2);
    let plan = AudioPlan {
        stored,
        target: AudioTarget {
            codec: AudioCodec::Aac,
            bit_rate: Some(128_000),
            channels: Some(2),
            sample_rate: None,
            down_mix: Some(AudioEncodingSettings::default()),
        },
    };
    let mut whole = setup.open_with(Some(&plan)).init_segment();
    for index in 0..setup.plan.lengths().len() {
        let segment = setup
            .open_with(Some(&plan))
            .media_segment(&setup.device, &setup.plan, index)
            .expect("the segment transcodes");
        whole.extend_from_slice(&segment);
    }
    let path = setup.write("encoded-audio.mp4", &whole);
    let lines = packets(&setup.tools, &path);
    assert_eq!(
        times_of(&lines, 0),
        source_times(&setup.clip, STREAMS[0]),
        "every picture once"
    );
    let ffmpeg = setup.tools.join("ffmpeg");
    let decode = |file: &Path| {
        conformance_case::ffmpeg_decode(&ffmpeg, file, "0:a:0", None).expect("decodes")
    };
    let theirs_file = setup.write("ffmpeg-audio.mp4", &[]);
    let status = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(&setup.clip)
        .args(["-map", "0:a:0", "-c:a", "aac", "-b:a", "128000"])
        .arg(&theirs_file)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg encodes");
    let reference = decode(&setup.clip);
    let max_lag = foxden_audio::max_lag(AudioCodec::Aac);
    let ours = foxden_audio::signal_compare::compare(&reference, &decode(&path), max_lag)
        .expect("compares");
    let theirs = foxden_audio::signal_compare::compare(&reference, &decode(&theirs_file), max_lag)
        .expect("compares");
    assert_eq!(ours.lag, 0, "ours {ours:?}");
    assert!(
        worst_channel(&ours) >= worst_channel(&theirs) - foxden_audio::SNR_MARGIN_DB
            && ours.worst_block_snr_db >= theirs.worst_block_snr_db - foxden_audio::BLOCK_MARGIN_DB,
        "ours {ours:?}, ffmpeg's {theirs:?}"
    );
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

#[test]
fn hdr10_fmp4_segments_are_tone_mapped() {
    check_fmp4_segments(HDR10_CLIP);
}

#[test]
fn dolby_vision_profile_8_fmp4_segments_are_tone_mapped_from_the_base_layer() {
    check_fmp4_segments(DOLBY_VISION_CLIP);
}

#[test]
fn av1_fmp4_segments_carry_every_picture() {
    check_fmp4_segments(AV1_CLIP);
}

#[test]
fn av1_ts_segments_decode_from_each_start() {
    check_ts_segments(AV1_CLIP);
}

#[test]
fn av1_hdr10_fmp4_segments_are_tone_mapped() {
    check_fmp4_segments(AV1_HDR10_CLIP);
}

#[test]
fn vp9_webm_fmp4_segments_carry_every_picture() {
    check_fmp4_segments(VP9_CLIP);
}

#[test]
fn hevc_output_fmp4_segments_carry_every_picture_from_keyframes() {
    check_fmp4_segments(H264_TO_HEVC_CLIP);
}

#[test]
fn hevc_output_ts_segments_decode_from_each_start() {
    check_ts_segments(H264_TO_HEVC_CLIP);
}

#[test]
fn hdr10_to_hevc_fmp4_segments_are_tone_mapped() {
    check_fmp4_segments(HDR10_TO_HEVC_CLIP);
}

#[test]
fn av1_output_fmp4_segments_carry_every_picture_from_keyframes() {
    check_fmp4_segments(H264_TO_AV1_CLIP);
}

#[test]
fn hdr10_to_av1_fmp4_segments_are_tone_mapped() {
    check_fmp4_segments(HDR10_TO_AV1_CLIP);
}
