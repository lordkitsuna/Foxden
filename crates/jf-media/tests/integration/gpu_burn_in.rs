//! P16.10d: a PGS track burnt in on the GPU path, compared with
//! jellyfin-ffmpeg running Jellyfin's subtitle graph (the canvas scaled
//! as `SubtitleScaling` says, then `overlay`) on the same file. Skipped
//! without a Vulkan video device (unless `JF_REQUIRE_GPU`) or
//! jellyfin-ffmpeg.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use jf_gpu::CodecDirection;
use jf_gpu::EncodeSettings;
use jf_gpu::Extent;
use jf_gpu::FrameRate;
use jf_gpu::GpuError;
use jf_gpu::RateControl;
use jf_gpu::ToneMapAlgorithm;
use jf_gpu::VideoDevice;
use jf_media::SegmentPlan;
use jf_media::colour_codes::ColourCodes;
use jf_media::gpu_encode::GpuEncode;
use jf_media::gpu_encode::GpuOutputCodec;
use jf_media::gpu_encode_settings;
use jf_media::gpu_transcode::GpuTranscode;
use jf_media::gpu_transcode::SubtitleBurnIn;
use jf_media::subtitle_scaling::SubtitleScaling;

use crate::pgs_script;
use crate::pgs_script::Canvas;
use crate::pgs_script::FRAME_RATE;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;
/// Seconds of video: three one-second segments.
const SECONDS: u32 = 3;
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

fn run(ffmpeg: &Path, arguments: &[&str]) -> Vec<u8> {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-y"])
        .args(arguments)
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

/// Test video (a keyframe a second) with the clean PGS script on
/// `canvas` as stream 1, in Matroska.
fn source(ffmpeg: &Path, dir: &Path, canvas: Canvas) -> PathBuf {
    let sup = dir.join("source.sup");
    std::fs::write(&sup, pgs_script::sup(&pgs_script::clean_sets(canvas))).expect("write");
    let mkv = dir.join("source.mkv");
    let video = format!("testsrc2=s={WIDTH}x{HEIGHT}:r={FRAME_RATE}:d={SECONDS}");
    let keyframes = FRAME_RATE.to_string();
    run(
        ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            &video,
            "-i",
            text(&sup),
            "-map",
            "0:v",
            "-map",
            "1:s",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-g",
            &keyframes,
            "-bf",
            "0",
            "-c:s",
            "copy",
            text(&mkv),
        ],
    );
    mkv
}

/// `mkv`'s pictures as ffmpeg makes them: with `graph`, or without.
fn ffmpeg_frames(ffmpeg: &Path, mkv: &Path, graph: Option<&str>) -> Vec<Vec<u8>> {
    let mut arguments = vec!["-i", text(mkv)];
    match graph {
        Some(graph) => arguments.extend(["-filter_complex", graph]),
        None => arguments.extend(["-map", "0:v"]),
    }
    arguments.extend(["-pix_fmt", "yuv420p", "-f", "rawvideo", "-"]);
    split(&run(ffmpeg, &arguments))
}

fn split(raw: &[u8]) -> Vec<Vec<u8>> {
    let size = usize::try_from(WIDTH * HEIGHT * 3 / 2).expect("small");
    raw.chunks_exact(size).map(<[u8]>::to_vec).collect()
}

/// The GPU path's segments of `mkv`, decoded by ffmpeg.
fn gpu_frames(
    ffmpeg: &Path,
    dir: &Path,
    mkv: &Path,
    device: &VideoDevice,
    scaling: SubtitleScaling,
) -> Vec<Vec<u8>> {
    let probe = jf_probe::probe_file(mkv).expect("probe");
    let source_colour =
        gpu_encode_settings::video_colour(ColourCodes::from_stream(&probe.streams[0]));
    let encode = GpuEncode {
        // HEVC: the H.264 encode damages a block of this source's frame
        // 19 on RADV (docs/pitfalls.md, "Vulkan H.264 encode").
        codec: GpuOutputCodec::Hevc,
        settings: EncodeSettings {
            width: WIDTH,
            height: HEIGHT,
            frame_rate: FrameRate {
                numerator: FRAME_RATE,
                denominator: 1,
            },
            keyframe_interval: 240,
            rate_control: RateControl::VariableBitrate {
                average_bits_per_second: 4_000_000,
                max_bits_per_second: 4_000_000,
            },
            colour: gpu_encode_settings::output_colour(source_colour),
        },
        source_colour,
        tone_mapping: ToneMapAlgorithm::Bt2390,
    };
    let burn_in = SubtitleBurnIn { stream: 1, scaling };
    let mut transcode = GpuTranscode::open(mkv, &probe, &[0], encode, Some(burn_in), device)
        .expect("the GPU takes the file");
    let plan =
        SegmentPlan::equal_lengths(1000, i64::from(SECONDS) * TICKS_PER_SECOND).expect("plan");
    let mut file = transcode.init_segment();
    for index in 0..plan.lengths().len() {
        let segment = transcode
            .media_segment(device, &plan, index)
            .expect("the segment transcodes");
        file.extend(segment);
    }
    let mp4 = dir.join("burnt.mp4");
    std::fs::write(&mp4, file).expect("write");
    ffmpeg_frames(ffmpeg, &mp4, None)
}

/// Peak signal-to-noise ratio of two equally long planes, in dB.
fn psnr(actual: &[u8], expected: &[u8]) -> f64 {
    let mut squared = 0.0;
    for (a, b) in actual.iter().zip(expected) {
        let difference = f64::from(*a) - f64::from(*b);
        squared += difference * difference;
    }
    let mean = squared / f64::from(u32::try_from(actual.len()).expect("small"));
    if mean == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 / mean).log10()
}

/// Where ffmpeg's subtitle changed the picture (luma moved by more than
/// 8): how many samples, and ours' mean distance there from ffmpeg's
/// and from the picture without subtitles.
#[derive(Debug)]
struct SubtitleErrors {
    samples: u32,
    to_burnt: f64,
    to_plain: f64,
}

fn subtitle_errors(ours: &[u8], burnt: &[u8], plain: &[u8]) -> SubtitleErrors {
    let mut errors = SubtitleErrors {
        samples: 0,
        to_burnt: 0.0,
        to_plain: 0.0,
    };
    for ((ours, burnt), plain) in ours.iter().zip(burnt).zip(plain) {
        if burnt.abs_diff(*plain) > 8 {
            errors.samples += 1;
            errors.to_burnt += f64::from(ours.abs_diff(*burnt));
            errors.to_plain += f64::from(ours.abs_diff(*plain));
        }
    }
    if errors.samples > 0 {
        errors.to_burnt /= f64::from(errors.samples);
        errors.to_plain /= f64::from(errors.samples);
    }
    errors
}

fn check(canvas: Canvas) {
    let (Some(ffmpeg), Some(device)) = (pgs_script::ffmpeg(), video_device()) else {
        return;
    };
    let profile = GpuOutputCodec::Hevc.profile();
    let size = Extent::new(WIDTH, HEIGHT);
    if !device
        .capabilities()
        .supports(CodecDirection::Encode, profile, size)
    {
        assert!(
            std::env::var_os("JF_REQUIRE_GPU").is_none(),
            "JF_REQUIRE_GPU is set, but the device cannot encode {profile}"
        );
        return;
    }
    let dir = tempfile::tempdir().expect("temporary folder");
    let mkv = source(&ffmpeg, dir.path(), canvas);
    let size = |value: u32| Some(i32::try_from(value).expect("small"));
    let scaling = SubtitleScaling::new(
        (size(WIDTH), size(HEIGHT)),
        (size(canvas.width), size(canvas.height)),
        (None, None),
        (None, None),
    )
    .expect("an output size");
    let graph = format!(
        "[0:1]{}[sub];[0:0]format=yuv420p[main];[main][sub]overlay=eof_action=pass:repeatlast=0",
        scaling.filters()
    );
    let burnt = ffmpeg_frames(&ffmpeg, &mkv, Some(&graph));
    let plain = ffmpeg_frames(&ffmpeg, &mkv, None);
    let ours = gpu_frames(&ffmpeg, dir.path(), &mkv, &device, scaling);
    let luma = usize::try_from(WIDTH * HEIGHT).expect("small");
    assert_eq!(ours.len(), plain.len(), "every picture");
    assert_eq!(burnt.len(), plain.len(), "ffmpeg's every picture");
    // Measured on RADV: whole frames 41 dB and up; at most 24 of 528
    // subtitle samples more than 24 apart (the scaled edges: ffmpeg's
    // fast_bilinear against libplacebo's filter); ours 2-4 from ffmpeg's
    // on the subtitle, 21-85 from the picture without it.
    for (index, ((ours, burnt), plain)) in ours.iter().zip(&burnt).zip(&plain).enumerate() {
        let (ours, burnt, plain) = (&ours[..luma], &burnt[..luma], &plain[..luma]);
        let whole = psnr(ours, burnt);
        assert!(whole >= 40.0, "frame {index}: {whole:.1} dB from ffmpeg's");
        let subtitle = subtitle_errors(ours, burnt, plain);
        let far = ours
            .iter()
            .zip(burnt)
            .filter(|(ours, burnt)| ours.abs_diff(**burnt) > 24)
            .count();
        let allowed = usize::try_from(subtitle.samples / 12 + 2).expect("small");
        assert!(
            far <= allowed,
            "frame {index}: {far} samples far from ffmpeg's, {subtitle:?}"
        );
        if subtitle.samples > 0 {
            assert!(
                subtitle.to_burnt * 4.0 < subtitle.to_plain,
                "frame {index}: the subtitle is not ffmpeg's, {subtitle:?}"
            );
        }
    }
}

#[test]
fn pgs_on_a_canvas_of_the_video_shape_is_stretched() {
    check(Canvas {
        width: 640,
        height: 480,
    });
}

#[test]
fn pgs_on_a_wider_canvas_is_scaled_and_cropped() {
    check(Canvas {
        width: 1920,
        height: 1080,
    });
}
