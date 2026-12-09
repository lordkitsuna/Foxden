//! The backend chain: native remux first, then the GPU, ffmpeg as the
//! fallback, the `Fail` policy, and the reasons each backend gives.

use std::path::PathBuf;

use jf_core::ItemId;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_gpu::GpuCapabilities;
use jf_media::EncodingJob;
use jf_media::EncodingRequest;
use jf_media::MediaSource;
use jf_media::backend_chain::BackendChain;
use jf_media::backend_chain::FallbackPolicy;
use jf_media::encoding_job::EncoderOptions;
use jf_media::encoding_job::TranscodePermissions;
use jf_media::gpu_backend::GpuAvailability;
use jf_media::media_backend::BackendKind;
use jf_media::transcoding_job::TranscodingJobKind;

fn stream(index: i32, kind: MediaStreamType, codec: &str) -> MediaStream {
    let mut stream = MediaStream::new(index, kind);
    stream.codec = Some(codec.to_owned());
    stream.bit_rate = Some(640_000);
    stream.audio.channels = Some(2);
    stream.video.width = Some(1920);
    stream.video.height = Some(1080);
    stream
}

/// A job for an MKV source of H.264 and `audio`, the client taking
/// `audio_codecs`.
fn job(audio: &str, audio_codecs: &str) -> EncodingJob {
    let mut source = MediaSource::new("abc".to_owned());
    source.container = Some("mkv".to_owned());
    source.run_time_ticks = Some(600_000_000);
    source.streams = vec![
        stream(0, MediaStreamType::Video, "h264"),
        stream(1, MediaStreamType::Audio, audio),
    ];
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("h264".to_owned());
    request.audio_codec = Some(audio_codecs.to_owned());
    request.media_source_id = Some("abc".to_owned());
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

#[test]
fn remuxes_stay_native() {
    let chain = BackendChain::new(FallbackPolicy::Ffmpeg, no_gpu(), None);
    let selection = chain.select(&job("aac", "aac"));
    assert_eq!(selection.chosen, Some(BackendKind::NativeRemux));
    assert!(selection.declines.is_empty());
}

#[test]
fn transcodes_fall_back_to_ffmpeg() {
    let job = job("truehd", "aac");
    let with_ffmpeg = BackendChain::new(
        FallbackPolicy::Ffmpeg,
        no_gpu(),
        Some(PathBuf::from("/usr/bin/ffmpeg")),
    );
    let selection = with_ffmpeg.select(&job);
    assert_eq!(selection.chosen, Some(BackendKind::Ffmpeg));
    assert_eq!(selection.declines.len(), 2);
    assert_eq!(selection.declines[0].backend, BackendKind::NativeRemux);
    assert_eq!(
        selection.declines[0].reason,
        "the truehd audio is transcoded"
    );
    assert_eq!(selection.declines[1].backend, BackendKind::Gpu);
    assert_eq!(
        selection.declines[1].reason,
        "no GPU pipeline: no Vulkan loader"
    );

    let without = BackendChain::new(FallbackPolicy::Ffmpeg, no_gpu(), None).select(&job);
    assert_eq!(without.chosen, None, "no binary");
    assert_eq!(without.declines[2].reason, "no ffmpeg binary was found");

    let fail = BackendChain::new(
        FallbackPolicy::Fail,
        no_gpu(),
        Some(PathBuf::from("/usr/bin/ffmpeg")),
    )
    .select(&job);
    assert_eq!(fail.chosen, None, "Fail leaves ffmpeg out");
    assert_eq!(
        fail.declines.len(),
        2,
        "only the native and GPU backends were asked"
    );
}

#[test]
fn a_found_gpu_still_declines_until_it_transcodes() {
    let gpu = GpuAvailability::Found(GpuCapabilities {
        device_name: "Test GPU".to_owned(),
        driver: "test".to_owned(),
        decode_queue_family: Some(1),
        encode_queue_family: None,
        codecs: Vec::new(),
    });
    let selection =
        BackendChain::new(FallbackPolicy::Fail, gpu, None).select(&job("truehd", "aac"));
    assert_eq!(selection.chosen, None, "nothing takes it");
    assert_eq!(
        selection.declines[1].reason,
        "the GPU pipeline does not transcode yet (Test GPU)"
    );
}

fn no_gpu() -> GpuAvailability {
    GpuAvailability::Missing("no Vulkan loader".to_owned())
}

#[test]
fn policies_parse() {
    assert_eq!("fail".parse(), Ok(FallbackPolicy::Fail));
    assert_eq!("FFMPEG".parse(), Ok(FallbackPolicy::Ffmpeg));
    assert!("gpu".parse::<FallbackPolicy>().is_err(), "unknown");
}
