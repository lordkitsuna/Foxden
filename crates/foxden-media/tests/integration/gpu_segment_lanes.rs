//! `GpuSegmentLanes`: a GPU playback's next segment made ahead on a
//! second lane, the segments timed as one transcode makes them in order
//! (the encoded sizes may differ while other GPU work runs), and seeks
//! served. Skipped without a Vulkan video device (unless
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
use foxden_media::gpu_playbacks::GpuPlaybacks;
use foxden_media::gpu_segment_lanes::GpuSegmentLanes;
use foxden_media::gpu_segment_lanes::LaneSettings;
use foxden_media::gpu_segment_lanes::SharedDevice;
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

/// Each fragment's start and each sample's duration, flags and
/// composition offset in an fMP4 media segment: what must match between
/// lanes. Encoded sizes are left out, since a hardware encoder's output may
/// change with other work on the GPU.
fn timing(segment: &[u8]) -> Vec<(u64, Vec<[u32; 3]>)> {
    let mut fragments = Vec::new();
    for (kind, moof) in boxes(segment) {
        if kind != *b"moof" {
            continue;
        }
        for (kind, traf) in boxes(moof) {
            if kind != *b"traf" {
                continue;
            }
            let mut start = 0;
            let mut samples = Vec::new();
            for (kind, body) in boxes(traf) {
                if kind == *b"tfdt" {
                    start = if body[0] == 1 {
                        u64::from_be_bytes(body[4..12].try_into().expect("8 bytes"))
                    } else {
                        u64::from(word(body, 4))
                    };
                } else if kind == *b"trun" {
                    samples = trun_samples(body);
                }
            }
            fragments.push((start, samples));
        }
    }
    fragments
}

/// A `trun`'s samples: duration, flags and composition offset (0 where
/// the box leaves them out).
fn trun_samples(body: &[u8]) -> Vec<[u32; 3]> {
    let flags = word(body, 0) & 0x00FF_FFFF;
    let count = word(body, 4);
    let mut at = 8;
    for (flag, size) in [(0x1, 4), (0x4, 4)] {
        if flags & flag != 0 {
            at += size;
        }
    }
    let mut samples = Vec::new();
    for _ in 0..count {
        let mut sample = [0; 3];
        for (flag, slot) in [
            (0x100, Some(0)),
            (0x200, None),
            (0x400, Some(1)),
            (0x800, Some(2)),
        ] {
            if flags & flag != 0 {
                if let Some(slot) = slot {
                    sample[slot] = word(body, at);
                }
                at += 4;
            }
        }
        samples.push(sample);
    }
    samples
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

/// The boxes in `bytes`: their type and body.
fn boxes(mut bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    while bytes.len() >= 8 {
        let size = usize::try_from(word(bytes, 0)).expect("small");
        let kind: [u8; 4] = bytes[4..8].try_into().expect("4 bytes");
        found.push((kind, &bytes[8..size]));
        bytes = &bytes[size..];
    }
    found
}

/// A device shared by no playback yet.
pub(crate) fn new_device() -> SharedDevice {
    SharedDevice {
        gpu: Arc::new(SharedGpu::new()),
        playbacks: Arc::new(GpuPlaybacks::new()),
    }
}

/// Lanes for `job` on `device`, cut by `plan`.
pub(crate) async fn open_lanes(
    device: &SharedDevice,
    job: EncodingJob,
    plan: SegmentPlan,
) -> Arc<GpuSegmentLanes> {
    let device = device.clone();
    let lanes =
        tokio::task::spawn_blocking(move || GpuSegmentLanes::open(device, settings(job), plan))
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
    let lanes = open_lanes(&new_device(), job, plan(&clip)).await;
    let first = lanes.segment(0).await.expect("segment 0");
    assert_eq!(timing(&first)[0].1.len(), 24, "a second of video");
    assert_eq!(
        timing(&first),
        timing(&expected[0]),
        "segment 0 as one transcode makes it"
    );
    let mut waited = Duration::ZERO;
    while !lanes.is_made(1) {
        assert!(waited < Duration::from_secs(30), "segment 1 made ahead");
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
    for (index, wanted) in expected.iter().enumerate().skip(1) {
        let made = lanes.segment(index).await.expect("a segment");
        assert_eq!(timing(&made), timing(wanted), "segment {index}");
    }
    // Back to the start, then past the end.
    let again = lanes.segment(0).await.expect("segment 0 again");
    assert_eq!(timing(&again), timing(&expected[0]), "segment 0 made again");
    // Two requests for one segment at once share it.
    let (first, second) = tokio::join!(lanes.segment(2), lanes.segment(2));
    assert_eq!(
        first.expect("segment 2"),
        second.expect("segment 2 again"),
        "the same segment"
    );
    assert!(
        matches!(
            lanes.segment(4).await,
            Err(foxden_media::RemuxError::NoSegment(4))
        ),
        "no fifth segment"
    );
}

/// Waits until `lanes` holds segment `index`, made ahead.
async fn made_ahead(lanes: &GpuSegmentLanes, index: usize) {
    let mut waited = Duration::ZERO;
    while !lanes.is_made(index) {
        assert!(
            waited < Duration::from_secs(30),
            "segment {index} made ahead"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += Duration::from_millis(20);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_playback_takes_the_spare_lane_away() {
    if !has_device() {
        return;
    }
    let clip = test_clip();
    let device = new_device();
    let first = open_lanes(&device, job(&clip, 256, 1_000_000), plan(&clip)).await;
    first.segment(0).await.expect("segment 0");
    made_ahead(&first, 1).await;
    assert_eq!(first.open_lanes(), 2, "alone, it reads ahead");
    let second = open_lanes(&device, job(&clip, 256, 1_000_000), plan(&clip)).await;
    second.segment(0).await.expect("the other's segment 0");
    first.segment(1).await.expect("segment 1, made ahead");
    assert_eq!(first.open_lanes(), 1, "the spare lane closed");
    first.segment(2).await.expect("segment 2");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!first.is_made(3), "nothing made ahead while shared");
    drop(second);
    first.segment(3).await.expect("segment 3");
    assert!(first.open_lanes() >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spare_lane_that_cannot_open_leaves_one() {
    if !has_device() {
        return;
    }
    let folder = tempfile::tempdir().expect("temp dir");
    let copy = folder.path().join("clip.mp4");
    std::fs::copy(clip(), &copy).expect("copied");
    let clip = Clip {
        path: copy.clone(),
        ..test_clip()
    };
    let job = job(&clip, 256, 1_000_000);
    let (expected, job) = {
        let plan = plan(&clip);
        tokio::task::spawn_blocking(move || (one_lane(job.clone(), &plan), job))
            .await
            .expect("made")
    };
    let lanes = open_lanes(&new_device(), job, plan(&clip)).await;
    // The open lane keeps its file; a new one finds none.
    std::fs::remove_file(&copy).expect("removed");
    for (index, wanted) in expected.iter().enumerate() {
        let made = lanes.segment(index).await.expect("a segment");
        assert_eq!(timing(&made), timing(wanted), "segment {index}");
    }
    assert_eq!(lanes.open_lanes(), 1, "it kept the lane it had");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_segment_failing_on_a_spare_lane_is_made_again_on_the_other() {
    if !has_device() {
        return;
    }
    let folder = tempfile::tempdir().expect("temp dir");
    let copy = folder.path().join("clip.mp4");
    std::fs::copy(clip(), &copy).expect("copied");
    let clip = Clip {
        path: copy.clone(),
        ..test_clip()
    };
    let lanes = open_lanes(&new_device(), job(&clip, 256, 1_000_000), plan(&clip)).await;
    lanes.segment(0).await.expect("segment 0");
    made_ahead(&lanes, 1).await;
    assert_eq!(lanes.open_lanes(), 2, "both lanes open");
    // Cut short (its last eighth), the file's last segment cannot be
    // read by either lane; the first can.
    let length = std::fs::metadata(&copy).expect("the copy").len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&copy)
        .and_then(|file| file.set_len(length * 7 / 8))
        .expect("cut short");
    let failed = lanes.segment(3).await;
    assert!(
        failed.is_err(),
        "failing on the last lane too, the request fails: {failed:?}"
    );
    assert_eq!(lanes.open_lanes(), 1, "the lane that failed first closed");
    lanes.segment(0).await.expect("segment 0, on the lane left");
    assert_eq!(lanes.open_lanes(), 1, "no lane opened again for now");
}

#[test]
fn a_playback_alone_encodes_at_a_better_quality_level() {
    if !has_device() {
        return;
    }
    let clip = test_clip();
    let plan = plan(&clip);
    let settings = settings(job(&clip, 256, 1_000_000));
    let gpu = SharedGpu::new();
    let device = gpu.device().expect("the device");
    let mut transcode = GpuTranscode::open_job(
        &settings.job,
        &device,
        &settings.tone_mapping,
        &settings.audio,
    )
    .expect("the job opens");
    assert_eq!(transcode.quality_level(), 0, "opened at the default");
    let shared = transcode
        .media_segment(&device, &plan, 0)
        .expect("a segment");
    transcode.set_alone(true);
    if transcode.quality_level() == 0 {
        eprintln!("the device offers one quality level");
        return;
    }
    let alone = transcode
        .media_segment(&device, &plan, 0)
        .expect("a segment");
    assert_eq!(transcode.quality_level(), 2, "kept: same parameter sets");
    assert_eq!(timing(&alone), timing(&shared), "the same pictures");
    assert_ne!(alone, shared, "encoded another way");
    decodes_cleanly(&[transcode.init_segment(), alone].concat());
    transcode.set_alone(false);
    assert_eq!(transcode.quality_level(), 0, "shared again");
}

/// Fails unless jellyfin-ffmpeg (when installed) decodes the fMP4 `stream`
/// without an error.
fn decodes_cleanly(stream: &[u8]) {
    let Some(tools) = std::env::var_os("JELLYFIN_FFMPEG_DIR") else {
        eprintln!("jellyfin-ffmpeg not found: the segment is not decoded");
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let path = folder.path().join("segment.mp4");
    std::fs::write(&path, stream).expect("written");
    let output = std::process::Command::new(PathBuf::from(tools).join("ffmpeg"))
        .args(["-v", "error", "-xerror", "-i"])
        .arg(&path)
        .args(["-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "the segment decodes: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
