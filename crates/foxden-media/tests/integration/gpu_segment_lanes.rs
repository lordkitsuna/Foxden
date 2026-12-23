//! `GpuSegmentLanes`: a GPU playback's next segment made ahead on a
//! second lane, the segments the same as one transcode makes in order,
//! and seeks served. Skipped without a Vulkan video device (unless
//! `FOXDEN_REQUIRE_GPU`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::ticks;
use foxden_gpu::GpuError;
use foxden_gpu::VideoDevice;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::SegmentPlan;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::gpu_segment_lanes::GpuSegmentLanes;
use foxden_media::gpu_segment_lanes::LaneSettings;
use foxden_media::gpu_transcode::GpuTranscode;
use foxden_media::shared_gpu::SharedGpu;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_media::video_encoding_settings::ToneMapping;

/// The GPU test clip: 4 s of 320x240 H.264 at 24 fps, AAC.
fn clip() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/gpu_h264_aac.mp4")
}

/// Whether a Vulkan video device is here (else the test is skipped).
fn has_device() -> bool {
    match VideoDevice::open() {
        Ok(_) => true,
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
            false
        }
        Err(error) => panic!("opening the device failed: {error}"),
    }
}

/// A clip to transcode: an MP4 of H.264 at 24 fps, with AAC or not.
pub(crate) struct Clip {
    pub(crate) path: PathBuf,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) seconds: i64,
    pub(crate) audio: bool,
}

/// The GPU test clip.
fn test_clip() -> Clip {
    Clip {
        path: clip(),
        width: 320,
        height: 240,
        seconds: 4,
        audio: true,
    }
}

/// `clip` transcoded to H.264 at `max_width` and `bit_rate`, its audio
/// copied, in fMP4 segments.
pub(crate) fn job(clip: &Clip, max_width: i32, bit_rate: i32) -> EncodingJob {
    let mut picture = MediaStream::new(0, MediaStreamType::Video);
    picture.codec = Some("h264".to_owned());
    picture.bit_rate = Some(2_000_000);
    picture.bit_depth = Some(8);
    picture.video.width = Some(clip.width);
    picture.video.height = Some(clip.height);
    picture.video.pixel_format = Some("yuv420p".to_owned());
    picture.video.real_frame_rate = Some(24.0);
    picture.video.average_frame_rate = Some(24.0);
    let mut streams = vec![picture];
    if clip.audio {
        let mut sound = MediaStream::new(1, MediaStreamType::Audio);
        sound.codec = Some("aac".to_owned());
        sound.bit_rate = Some(64_000);
        sound.audio.channels = Some(2);
        streams.push(sound);
    }
    let mut source = MediaSource::new("clip".to_owned());
    source.path = Some(clip.path.to_string_lossy().into_owned());
    source.container = Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned());
    source.run_time_ticks = Some(clip.seconds * ticks::PER_SECOND);
    source.streams = streams;
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("h264".to_owned());
    if clip.audio {
        request.audio_codec = Some("aac".to_owned());
    }
    request.media_source_id = Some("clip".to_owned());
    request.max_width = Some(max_width);
    request.video_bit_rate = Some(bit_rate);
    request.segment_container = Some("mp4".to_owned());
    let permissions = TranscodePermissions {
        video: true,
        audio: true,
    };
    EncodingJob::new(
        request,
        source,
        true,
        TranscodingJobKind::Hls,
        "m3u8",
        permissions,
        EncoderOptions::default(),
    )
}

/// One second segments of `clip`.
pub(crate) fn plan(clip: &Clip) -> SegmentPlan {
    SegmentPlan::equal_lengths(1000, clip.seconds * ticks::PER_SECOND).expect("a plan")
}

pub(crate) fn settings(job: EncodingJob) -> LaneSettings {
    LaneSettings {
        job,
        tone_mapping: ToneMapping::default(),
        audio: AudioEncodingSettings::default(),
        fmp4: true,
    }
}

/// The segments one transcode makes of `job`, in order.
pub(crate) fn one_lane(job: EncodingJob, plan: &SegmentPlan) -> Vec<Vec<u8>> {
    let gpu = SharedGpu::new();
    let device = gpu.device().expect("the device");
    let settings = settings(job);
    let mut transcode = GpuTranscode::open_job(
        &settings.job,
        &device,
        &settings.tone_mapping,
        &settings.audio,
    )
    .expect("the job opens");
    (0..plan.lengths().len())
        .map(|index| {
            transcode
                .media_segment(&device, plan, index)
                .expect("a segment")
        })
        .collect()
}

/// Lanes for `job`, cut by `plan`.
pub(crate) async fn open_lanes(job: EncodingJob, plan: SegmentPlan) -> Arc<GpuSegmentLanes> {
    let lanes = tokio::task::spawn_blocking(move || {
        GpuSegmentLanes::open(Arc::new(SharedGpu::new()), settings(job), plan)
    })
    .await
    .expect("opened")
    .expect("the job opens");
    Arc::new(lanes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_segment_is_made_ahead_and_seeks_are_served() {
    if !has_device() {
        return;
    }
    let clip = test_clip();
    let job = job(&clip, 256, 1_000_000);
    let (expected, job) = {
        let plan = plan(&clip);
        tokio::task::spawn_blocking(move || (one_lane(job.clone(), &plan), job))
            .await
            .expect("made")
    };
    let lanes = open_lanes(job, plan(&clip)).await;
    let first = lanes.segment(0).await.expect("segment 0");
    assert_eq!(first, expected[0], "segment 0 as one transcode makes it");
    let mut waited = Duration::ZERO;
    while !lanes.is_made(1) {
        assert!(waited < Duration::from_secs(30), "segment 1 made ahead");
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    for (index, wanted) in expected.iter().enumerate().skip(1) {
        let made = lanes.segment(index).await.expect("a segment");
        assert_eq!(&made, wanted, "segment {index}");
    }
    // Back to the start, then past the end.
    let again = lanes.segment(0).await.expect("segment 0 again");
    assert_eq!(again, expected[0], "segment 0 made again");
    assert!(
        matches!(
            lanes.segment(4).await,
            Err(foxden_media::RemuxError::NoSegment(4))
        ),
        "no fifth segment"
    );
}
