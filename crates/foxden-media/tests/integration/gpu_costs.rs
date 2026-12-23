//! What a GPU HLS segment costs: its setup against its frames, and how
//! many frames a second one job and several at once get (run in release:
//! `cargo test -p foxden-media --release --test integration gpu_costs::
//! -- --ignored --nocapture`). Ignored: it times, and takes the GPU for
//! some seconds (a two second 1080p clip it makes with jellyfin-ffmpeg).
//! `docs/pitfalls.md` ("GPU segment costs") has what it measured.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use std::time::Instant;

use foxden_gpu::EncodeSettings;
use foxden_gpu::FrameRate;
use foxden_gpu::PlaceboStage;
use foxden_gpu::RateControl;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::VideoDevice;
use foxden_media::SegmentPlan;
use foxden_media::colour_codes::ColourCodes;
use foxden_media::gpu_encode::GpuEncode;
use foxden_media::gpu_encode::GpuOutputCodec;
use foxden_media::gpu_encode_settings;
use foxden_media::gpu_encoder::GpuEncoder;
use foxden_media::gpu_transcode::GpuTranscode;
use foxden_media::gpu_transcode::Transcoding;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const FRAMES_PER_SECOND: u32 = 24;
const TICKS_PER_SECOND: i64 = 10_000_000;

/// The median of `samples`.
fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
#[ignore = "a benchmark"]
fn segment_setup_and_frames() {
    let device = VideoDevice::open().expect("a video device");
    let tools = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR").expect("jellyfin-ffmpeg"));
    let clip = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gpu_costs_1080p.mp4");
    if !clip.exists() {
        let status = Command::new(tools.join("ffmpeg"))
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!(
                "testsrc2=size={WIDTH}x{HEIGHT}:rate={FRAMES_PER_SECOND}:duration=2"
            ))
            .args([
                "-c:v", "libx264", "-preset", "veryfast", "-g", "24", "-bf", "2",
            ])
            .arg(&clip)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success());
    }
    let probe = foxden_probe::probe_file(&clip).expect("probe");
    let source_colour =
        gpu_encode_settings::video_colour(ColourCodes::from_stream(&probe.streams[0]));
    let settings = EncodeSettings {
        width: WIDTH,
        height: HEIGHT,
        frame_rate: FrameRate {
            numerator: FRAMES_PER_SECOND,
            denominator: 1,
        },
        keyframe_interval: 240,
        rate_control: RateControl::VariableBitrate {
            average_bits_per_second: 8_000_000,
            max_bits_per_second: 8_000_000,
        },
        colour: gpu_encode_settings::output_colour(source_colour),
        quality_level: 0,
    };
    let encode = GpuEncode {
        codec: GpuOutputCodec::H264,
        settings,
        source_colour,
        tone_mapping: ToneMapAlgorithm::Bt2390,
    };
    let plan = SegmentPlan::equal_lengths(1000, 2 * TICKS_PER_SECOND).expect("plan");

    let mut setups = Vec::new();
    for _ in 0..7 {
        let started = Instant::now();
        let stage = PlaceboStage::new(&device).expect("stage");
        let encoder = GpuEncoder::new(&device, encode.codec, &encode.settings).expect("encoder");
        let frame = encoder.new_frame(&stage).expect("frame");
        drop(frame);
        drop(encoder);
        drop(stage);
        setups.push(started.elapsed());
    }
    let mut segments = Vec::new();
    for round in 0..4 {
        for index in 0..plan.lengths().len() {
            let started = Instant::now();
            let mut transcode = GpuTranscode::open(
                &clip,
                &probe,
                &[0],
                Transcoding {
                    encode,
                    burn_in: None,
                    audio: None,
                },
                &device,
            )
            .expect("the GPU takes the clip");
            transcode
                .media_segment(&device, &plan, index)
                .expect("the segment transcodes");
            if round > 0 {
                segments.push(started.elapsed());
            }
        }
    }
    // Jobs at once: if two get near twice the frames a second, a lone
    // job leaves the engines idle while the host waits.
    for jobs in 1..=3_u32 {
        let started = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| {
                    for _ in 0..3 {
                        for index in 0..plan.lengths().len() {
                            let mut transcode = GpuTranscode::open(
                                &clip,
                                &probe,
                                &[0],
                                Transcoding {
                                    encode,
                                    burn_in: None,
                                    audio: None,
                                },
                                &device,
                            )
                            .expect("the GPU takes the clip");
                            transcode
                                .media_segment(&device, &plan, index)
                                .expect("the segment transcodes");
                        }
                    }
                });
            }
        });
        let frames = f64::from(jobs * 3 * 2 * FRAMES_PER_SECOND);
        eprintln!(
            "  {jobs} at once: {:.0} fps in all",
            frames / started.elapsed().as_secs_f64()
        );
    }
    let setup = median(setups[1..].to_vec());
    let segment = median(segments);
    let frames = FRAMES_PER_SECOND;
    let per_frame = segment.saturating_sub(setup) / frames;
    eprintln!(
        "1080p H.264 -> H.264, 1 s segments: setup (stage, encoder, frame) {setup:?} \
         (first {:?}); segment {segment:?}; per frame {per_frame:?} ({:.0} fps)",
        setups[0],
        1.0 / per_frame.as_secs_f64()
    );
}

/// A client fetching every segment of a 6 s 1080p clip (made 720p) as soon as the
/// last one came, from one transcode and from `GpuSegmentLanes` (the
/// next segment made ahead): the wall time of each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a benchmark"]
async fn read_ahead_lanes() {
    use crate::gpu_segment_lanes::Clip;

    let tools = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR").expect("jellyfin-ffmpeg"));
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("gpu_lanes_1080p.mp4");
    if !path.exists() {
        let status = Command::new(tools.join("ffmpeg"))
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!(
                "testsrc2=size={WIDTH}x{HEIGHT}:rate={FRAMES_PER_SECOND}:duration=6"
            ))
            .args([
                "-c:v", "libx264", "-preset", "veryfast", "-g", "24", "-bf", "2",
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success());
    }
    let clip = Clip {
        path,
        width: i32::try_from(WIDTH).expect("small"),
        height: i32::try_from(HEIGHT).expect("small"),
        seconds: 6,
        audio: false,
    };
    let job = crate::gpu_segment_lanes::job(&clip, 1280, 4_000_000);
    for round in 0..3 {
        let plan = crate::gpu_segment_lanes::plan(&clip);
        let one = job.clone();
        let started = Instant::now();
        let segments = tokio::task::spawn_blocking(move || {
            crate::gpu_segment_lanes::one_lane(one, &plan).len()
        })
        .await
        .expect("made");
        let alone = started.elapsed();
        let lanes = crate::gpu_segment_lanes::open_lanes(
            &crate::gpu_segment_lanes::new_device(),
            job.clone(),
            crate::gpu_segment_lanes::plan(&clip),
        )
        .await;
        let started = Instant::now();
        for index in 0..segments {
            lanes.segment(index).await.expect("a segment");
        }
        let ahead = started.elapsed();
        println!(
            "round {round}: {segments} segments, one transcode {alone:.2?}, lanes {ahead:.2?} ({:.2}x)",
            alone.as_secs_f64() / ahead.as_secs_f64()
        );
    }
}
