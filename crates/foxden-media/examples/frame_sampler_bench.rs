//! Times `GpuFrameSampler` on a file: `cargo run --release -p foxden-media
//! --example frame_sampler_bench -- <file> [interval ms] [width ...]`.
//! With `BENCH_FFMPEG=<ffmpeg>` set, times `FfmpegFrameSampler` instead.
//! Writes the first thumbnail of the first width as `first.ppm` in the
//! working directory, for a look.

use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;

use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::VideoDevice;
use foxden_media::ffmpeg_frame_sampler;
use foxden_media::ffmpeg_frame_sampler::FfmpegFrameSampler;
use foxden_media::gpu_frame_sampler::GpuFrameSampler;
use foxden_media::sample_point;
use foxden_media::sample_point::RgbFrame;
use foxden_media::sample_point::SamplePoint;
use foxden_media::sample_point::ThumbnailSize;
use foxden_probe::ProbeResult;

/// What to sample.
struct Plan {
    path: PathBuf,
    probe: ProbeResult,
    stream: usize,
    points: Vec<SamplePoint>,
    sizes: Vec<ThumbnailSize>,
}

fn main() {
    let plan = plan();
    let alone = plan
        .points
        .iter()
        .filter(|point| point.keyframe_only())
        .count();
    let started = Instant::now();
    let (mode, count) = match std::env::var("BENCH_FFMPEG") {
        Ok(ffmpeg) => ("ffmpeg", with_ffmpeg(&plan, PathBuf::from(ffmpeg))),
        Err(_) => ("gpu", with_gpu(&plan)),
    };
    let elapsed = started.elapsed();
    println!(
        "{mode}: {count}/{} thumbnails ({alone} keyframes alone) at {:?} in {elapsed:.2?}",
        plan.points.len(),
        plan.sizes
    );
}

fn plan() -> Plan {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().expect("a file"));
    let interval: i32 = args
        .next()
        .map_or(10_000, |text| text.parse().expect("an interval"));
    let mut widths: Vec<u32> = args.map(|text| text.parse().expect("a width")).collect();
    if widths.is_empty() {
        widths.push(320);
    }
    let probe = foxden_probe::probe_file(&path).expect("probes");
    let video = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video"))
        .expect("a video stream");
    let (width, height) = (video.width.unwrap_or(0), video.height.unwrap_or(0));
    let sizes = widths
        .iter()
        .map(|&wanted| sample_point::thumbnail_size(wanted, width, height))
        .collect();
    let stream = video.index;
    let keyframes = probe.keyframes.clone().expect("keyframes");
    let windows = sample_point::windows(keyframes.total_duration_ticks, interval);
    Plan {
        points: sample_point::sample_points(&windows, &keyframes.keyframe_ticks),
        path,
        probe,
        stream,
        sizes,
    }
}

fn with_gpu(plan: &Plan) -> usize {
    let device = VideoDevice::open().expect("a GPU");
    let mut sampler = GpuFrameSampler::open(
        &plan.path,
        &plan.probe,
        plan.stream,
        ToneMapAlgorithm::default(),
    )
    .expect("opens");
    let mut count = 0;
    sampler
        .sample(&device, &plan.points, &plan.sizes, |point| {
            if point.position == 0 {
                write_ppm(Path::new("first.ppm"), &point.frames[0]);
            }
            count += 1;
        })
        .expect("samples");
    count
}

fn with_ffmpeg(plan: &Plan, ffmpeg: PathBuf) -> usize {
    let sampler = FfmpegFrameSampler {
        ffmpeg,
        file: plan.path.clone(),
        stream: plan.stream,
        start_ticks: ffmpeg_frame_sampler::start_ticks(&plan.probe),
        prefilter: None,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let mut sampled = Vec::new();
    runtime
        .block_on(sampler.sample(&plan.points, &plan.sizes, |point| sampled.push(point)))
        .expect("samples");
    if let Some(point) = sampled.first() {
        write_ppm(Path::new("first.ppm"), &point.frames[0]);
    }
    sampled.len()
}

fn write_ppm(path: &Path, frame: &RgbFrame) {
    let mut ppm = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    ppm.extend_from_slice(&frame.pixels);
    std::fs::write(path, ppm).expect("writes");
}
