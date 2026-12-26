//! P19.1b: trickplay's frame pass (ADR 0062). `FfmpegFrameSampler`
//! samples every window at every size; `GpuFrameSampler` picks the same
//! picture for each window of a clip (keyframes at 0 s and 2 s, windows
//! of 1 s: two keyframes alone, two decoded forward) and draws it alike.
//! Skipped without jellyfin-ffmpeg, and the GPU's tests without a Vulkan
//! video device (unless `FOXDEN_REQUIRE_GPU`).

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use foxden_media::ffmpeg_frame_sampler;
use foxden_media::ffmpeg_frame_sampler::FfmpegFrameSampler;
use foxden_media::sample_point;
use foxden_media::sample_point::SamplePoint;
use foxden_media::sample_point::SampledPoint;
use foxden_media::sample_point::ThumbnailSize;
use foxden_probe::ProbeResult;

/// Two widths: one scaled down, one as large as the source.
const WIDTHS: [u32; 2] = [128, 320];

struct Clip {
    path: PathBuf,
    probe: ProbeResult,
    points: Vec<SamplePoint>,
    sizes: Vec<ThumbnailSize>,
}

fn clip(name: &str) -> Clip {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name);
    let probe = foxden_probe::probe_file(&path).expect("probes");
    let keyframes = probe.keyframes.clone().expect("keyframes");
    let windows = sample_point::windows(keyframes.total_duration_ticks, 1000);
    let points = sample_point::sample_points(&windows, &keyframes.keyframe_ticks);
    let video = &probe.streams[0];
    let sizes = WIDTHS
        .iter()
        .map(|&width| {
            sample_point::thumbnail_size(
                width,
                video.width.expect("a width"),
                video.height.expect("a height"),
            )
        })
        .collect();
    Clip {
        path,
        probe,
        points,
        sizes,
    }
}

fn ffmpeg() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

fn with_ffmpeg(ffmpeg: PathBuf, clip: &Clip) -> Vec<SampledPoint> {
    let sampler = FfmpegFrameSampler {
        ffmpeg,
        file: clip.path.clone(),
        stream: 0,
        start_ticks: ffmpeg_frame_sampler::start_ticks(&clip.probe),
        prefilter: None,
    };
    let mut sampled = Vec::new();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(sampler.sample(&clip.points, &clip.sizes, |point| sampled.push(point)))
        .expect("ffmpeg samples");
    sampled
}

fn positions(sampled: &[SampledPoint]) -> Vec<usize> {
    sampled.iter().map(|point| point.position).collect()
}

#[test]
fn ffmpeg_samples_every_window_at_every_size() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found");
        return;
    };
    // The second starts at -21 ms (the audio's priming).
    for name in ["gpu_h264_aac.mp4", "h264_aac_subs.mkv"] {
        let clip = clip(name);
        let sampled = with_ffmpeg(ffmpeg.clone(), &clip);
        let every: Vec<usize> = (0..clip.points.len()).collect();
        assert_eq!(positions(&sampled), every, "{name}");
        for point in &sampled {
            for (frame, size) in point.frames.iter().zip(&clip.sizes) {
                assert_eq!((frame.width, frame.height), (size.width, size.height));
                assert_eq!(frame.pixels.len(), (size.width * size.height * 3) as usize);
            }
        }
    }
    let alone: Vec<bool> = clip("gpu_h264_aac.mp4")
        .points
        .iter()
        .map(SamplePoint::keyframe_only)
        .collect();
    assert_eq!(alone, [true, false, true, false]);
}

/// Through a channel of one slot to a slow consumer, as trickplay and
/// chapter pictures hand them over: each point waits for room, none is
/// lost, and no more than the slot and the one being sent are ever out.
#[test]
fn ffmpeg_waits_for_a_slow_consumer() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found");
        return;
    };
    let clip = clip("gpu_h264_aac.mp4");
    let sampler = FfmpegFrameSampler {
        ffmpeg,
        file: clip.path.clone(),
        stream: 0,
        start_ticks: ffmpeg_frame_sampler::start_ticks(&clip.probe),
        prefilter: None,
    };
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<SampledPoint>(1);
    let consumer = std::thread::spawn(move || {
        let mut positions = Vec::new();
        while let Some(point) = receiver.blocking_recv() {
            thread::sleep(Duration::from_millis(50));
            positions.push(point.position);
        }
        positions
    });
    let mut most_waiting = 0;
    let sending = &sender;
    let waiting = &mut most_waiting;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(sampler.sample_awaiting(&clip.points, &clip.sizes, |point| {
            *waiting = (*waiting).max(sending.max_capacity() - sending.capacity());
            async move {
                sending.send(point).await.expect("the consumer runs");
            }
        }))
        .expect("ffmpeg samples");
    drop(sender);
    let positions = consumer.join().expect("the consumer ends");
    let every: Vec<usize> = (0..clip.points.len()).collect();
    assert_eq!(positions, every, "every point, in order");
    assert!(
        most_waiting <= 1,
        "at most the slot was full: {most_waiting}"
    );
}

#[cfg(feature = "gpu")]
mod gpu {
    use foxden_gpu::GpuError;
    use foxden_gpu::ToneMapAlgorithm;
    use foxden_gpu::VideoDevice;
    use foxden_media::gpu_frame_sampler::GpuFrameSampler;
    use foxden_media::sample_point::RgbFrame;
    use foxden_media::sample_point::SampledPoint;

    use super::Clip;

    pub(super) fn video_device() -> Option<VideoDevice> {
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

    fn with_gpu(device: &VideoDevice, clip: &Clip) -> Vec<SampledPoint> {
        let mut sampler =
            GpuFrameSampler::open(&clip.path, &clip.probe, 0, ToneMapAlgorithm::default())
                .expect("opens");
        let mut sampled = Vec::new();
        sampler
            .sample(device, &clip.points, &clip.sizes, |point| {
                sampled.push(point)
            })
            .expect("the GPU samples");
        sampled
    }

    /// The mean absolute difference of two pictures' bytes.
    #[expect(clippy::cast_precision_loss, reason = "a mean of small pictures")]
    fn difference(left: &RgbFrame, right: &RgbFrame) -> f64 {
        assert_eq!(
            (left.width, left.height),
            (right.width, right.height),
            "pictures of one size"
        );
        let total: u64 = left
            .pixels
            .iter()
            .zip(&right.pixels)
            .map(|(left, right)| u64::from(left.abs_diff(*right)))
            .sum();
        total as f64 / left.pixels.len() as f64
    }

    #[test]
    fn the_gpu_draws_what_ffmpeg_draws() {
        let Some(ffmpeg) = super::ffmpeg() else {
            eprintln!("jellyfin-ffmpeg not found");
            return;
        };
        let Some(device) = video_device() else {
            return;
        };
        for name in [
            "gpu_h264_aac.mp4",
            "gpu_hevc_aac.mp4",
            "gpu_hevc10_aac.mp4",
            "gpu_av1_aac.mp4",
            "gpu_vp9_opus.webm",
        ] {
            let clip = super::clip(name);
            let gpu = with_gpu(&device, &clip);
            let reference = super::with_ffmpeg(ffmpeg.clone(), &clip);
            let every: Vec<usize> = (0..clip.points.len()).collect();
            assert_eq!(super::positions(&gpu), every, "{name}");
            assert_eq!(super::positions(&reference), every, "{name}");
            for (ours, theirs) in gpu.iter().zip(&reference) {
                let position = ours.position;
                for (size, (ours, theirs)) in ours.frames.iter().zip(&theirs.frames).enumerate() {
                    // The scalers and conversions differ a little (about
                    // 2.5 at the source's size, 7 scaled down); another
                    // window's picture differs by 15 or more.
                    let same = difference(ours, theirs);
                    assert!(same < 8.0, "{name} point {position} size {size}: {same:.2}");
                    for other in &reference {
                        let apart = difference(ours, &other.frames[size]);
                        assert!(
                            other.position == position || apart > 2.0 * same,
                            "{name} point {position} looks like point {}",
                            other.position
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hdr_is_tone_mapped_on_the_gpu() {
        let Some(device) = video_device() else {
            return;
        };
        let clip = super::clip("gpu_hevc_hdr10_aac.mp4");
        let gpu = with_gpu(&device, &clip);
        assert_eq!(gpu.len(), clip.points.len());
        for point in &gpu {
            // Tone mapped to SDR: the pictures span dark to bright.
            let pixels = &point.frames[1].pixels;
            let darkest = pixels.iter().min().copied().unwrap_or(0);
            let brightest = pixels.iter().max().copied().unwrap_or(0);
            assert!(
                darkest < 40 && brightest > 200,
                "point {}: {darkest} to {brightest}",
                point.position
            );
        }
    }

    /// Sources the GPU transcode leaves to ffmpeg go to ffmpeg for
    /// thumbnails too, before any device is used.
    #[test]
    fn sources_the_gpu_does_not_decode_are_refused() {
        let open = |name: &str| {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata/media")
                .join(name);
            let probe = foxden_probe::probe_file(&path).expect("probes");
            GpuFrameSampler::open(&path, &probe, 0, ToneMapAlgorithm::default()).map(|_| ())
        };
        for name in [
            "hevc_dovi_p5.mp4",
            "h264_interlaced.mp4",
            "h264_422.mkv",
            "hevc_444.mkv",
            "vp9_444_12bit.webm",
        ] {
            assert!(open(name).is_err(), "{name}");
        }
        open("gpu_hevc_dovi_p8_aac.mp4").expect("profile 8 through its base layer");
        open("gpu_hevc_hdr10_aac.mp4").expect("HDR10");
    }
}

/// Generates `gpu_h264_aac.mp4`'s sets (320x240; 1 s apart, 2x2 sheets,
/// widths 128 and 400) with `backends`.
fn generate_with(
    backends: &foxden_media::sampler_backends::SamplerBackends,
) -> Vec<foxden_media::trickplay_generator::GeneratedSet> {
    use foxden_media::trickplay_generator::TrickplayRequest;
    use foxden_media::trickplay_sheets::SheetLayout;

    let request = TrickplayRequest {
        path: clip("gpu_h264_aac.mp4").path,
        stream: 0,
        widths: vec![128, 400],
        layout: SheetLayout {
            interval: 1000,
            tile_width: 2,
            tile_height: 2,
            jpeg_quality: 90,
        },
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(foxden_media::trickplay_generator::generate(
            &request, backends,
        ))
        .expect("generates")
}

/// The four thumbnails of each width on one 2x2 sheet.
fn assert_sets(sets: &[foxden_media::trickplay_generator::GeneratedSet]) {
    let widths: Vec<i32> = sets.iter().map(|set| set.width).collect();
    assert_eq!(widths, [128, 320], "400 is wider than the video");
    for set in sets {
        assert_eq!(set.sheets.thumbnail_count, 4, "a thumbnail a second");
        assert_eq!(set.sheets.sheets.len(), 1, "one sheet holds four");
        let sheet = image::load_from_memory(&set.sheets.sheets[0]).expect("a JPEG");
        assert_eq!(
            (sheet.width(), sheet.height()),
            (set.size.width * 2, set.size.height * 2),
            "a full 2x2 sheet"
        );
    }
}

#[test]
fn ffmpeg_generates_sets() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found");
        return;
    };
    let backends = foxden_media::sampler_backends::SamplerBackends {
        ffmpeg: Some(ffmpeg),
        ..Default::default()
    };
    assert_sets(&generate_with(&backends));
}

#[cfg(feature = "gpu")]
#[test]
fn the_gpu_generates_sets() {
    use std::sync::Arc;

    use foxden_media::shared_gpu::SharedGpu;

    if gpu::video_device().is_none() {
        return;
    }
    // No ffmpeg: a GPU failure fails the test.
    let backends = foxden_media::sampler_backends::SamplerBackends {
        gpu: Some(Arc::new(SharedGpu::new())),
        ..Default::default()
    };
    assert_sets(&generate_with(&backends));
}

/// Takes `gpu_h264_aac.mp4`'s pictures at 0, 2 and 1 seconds with
/// `backends`.
fn chapter_pictures_with(
    backends: &foxden_media::sampler_backends::SamplerBackends,
) -> foxden_media::chapter_pictures::ChapterPictures {
    use foxden_media::chapter_pictures::ChapterPictureRequest;

    let second = 10_000_000;
    let request = ChapterPictureRequest {
        path: clip("gpu_h264_aac.mp4").path,
        stream: 0,
        times: vec![0, 2 * second, second],
        jpeg_quality: 90,
        max_size: None,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(foxden_media::chapter_pictures::extract(&request, backends))
        .expect("extracts")
}

/// A full-size JPEG for every time.
fn assert_chapter_pictures(pictures: &foxden_media::chapter_pictures::ChapterPictures) {
    assert_eq!(pictures.len(), 3, "one per time");
    for picture in pictures {
        let picture = picture.as_ref().expect("a picture");
        let decoded = image::load_from_memory(picture).expect("a JPEG");
        assert_eq!(
            (decoded.width(), decoded.height()),
            (320, 240),
            "the video's size"
        );
    }
}

#[test]
fn ffmpeg_takes_chapter_pictures() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found");
        return;
    };
    let backends = foxden_media::sampler_backends::SamplerBackends {
        ffmpeg: Some(ffmpeg),
        ..Default::default()
    };
    assert_chapter_pictures(&chapter_pictures_with(&backends));
}

#[cfg(feature = "gpu")]
#[test]
fn the_gpu_takes_chapter_pictures() {
    use std::sync::Arc;

    use foxden_media::shared_gpu::SharedGpu;

    if gpu::video_device().is_none() {
        return;
    }
    // No ffmpeg: a GPU failure fails the test.
    let backends = foxden_media::sampler_backends::SamplerBackends {
        gpu: Some(Arc::new(SharedGpu::new())),
        ..Default::default()
    };
    assert_chapter_pictures(&chapter_pictures_with(&backends));
}

#[cfg(feature = "gpu")]
#[test]
fn a_lost_device_is_opened_again() {
    use std::sync::Arc;

    use foxden_media::shared_gpu::SharedGpu;

    if gpu::video_device().is_none() {
        return;
    }
    let shared = SharedGpu::new();
    let first = shared.device().expect("the device opens");
    let again = shared.device().expect("the device stays");
    assert!(Arc::ptr_eq(&first, &again), "kept while it works");
    foxden_gpu::record_device_loss();
    let reopened = shared.device().expect("the device opens again");
    assert!(!Arc::ptr_eq(&first, &reopened), "a lost device is replaced");
}
