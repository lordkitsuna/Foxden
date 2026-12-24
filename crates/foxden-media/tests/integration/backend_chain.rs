//! The backend chain: native remux first, then the GPU, ffmpeg as the
//! fallback, the `Fail` policy, and the reasons each backend gives.

use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_gpu::CodecCapability;
use foxden_gpu::CodecDirection;
use foxden_gpu::CodecProfile;
use foxden_gpu::Extent;
use foxden_gpu::GpuCapabilities;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::backend_chain::BackendChain;
use foxden_media::backend_chain::FallbackPolicy;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::gpu_backend::GpuAvailability;
use foxden_media::media_backend::BackendKind;
use foxden_media::transcoding_job::TranscodingJobKind;

fn stream(index: i32, kind: MediaStreamType, codec: &str) -> MediaStream {
    let mut stream = MediaStream::new(index, kind);
    stream.codec = Some(codec.to_owned());
    stream.bit_rate = Some(640_000);
    stream.audio.channels = Some(2);
    stream.video.width = Some(1920);
    stream.video.height = Some(1080);
    stream.video.pixel_format = Some("yuv420p".to_owned());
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
        "truehd audio is not decoded natively"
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
fn ffmpeg_takes_only_when_it_is_in_the_chain() {
    let job = job("truehd", "aac");
    let ffmpeg = || Some(PathBuf::from("/usr/bin/ffmpeg"));
    assert!(BackendChain::new(FallbackPolicy::Ffmpeg, no_gpu(), ffmpeg()).ffmpeg_takes(&job));
    assert!(!BackendChain::new(FallbackPolicy::Ffmpeg, no_gpu(), None).ffmpeg_takes(&job));
    assert!(!BackendChain::new(FallbackPolicy::Fail, no_gpu(), ffmpeg()).ffmpeg_takes(&job));
}

/// A device that decodes and encodes H.264 High from 128x128 to
/// `max` square; it encodes on queue family `encode`, when given.
fn test_gpu(max: u32, encode: Option<u32>) -> GpuAvailability {
    let capability = |direction| CodecCapability {
        direction,
        profile: CodecProfile::H264High,
        min_extent: Extent::new(128, 128),
        max_extent: Extent::new(max, max),
        max_reference_slots: 17,
        max_active_references: 16,
        max_level: None,
        frame_alignment: None,
    };
    let mut codecs = vec![capability(CodecDirection::Decode)];
    if encode.is_some() {
        codecs.push(capability(CodecDirection::Encode));
    }
    GpuAvailability::Found(GpuCapabilities {
        device_name: "Test GPU".to_owned(),
        driver: "test".to_owned(),
        decode_queue_family: Some(1),
        encode_queue_family: encode,
        hidden_encoding: None,
        codecs,
    })
}

/// `job` with its H.264 video transcoded to 1280 wide at 4 Mbit/s.
fn transcode(mut job: EncodingJob) -> EncodingJob {
    let mut request = job.request.clone();
    request.max_width = Some(1280);
    request.video_bit_rate = Some(4_000_000);
    job = EncodingJob::new(
        request,
        job.media_source.clone(),
        true,
        job.transcoding,
        "m3u8",
        TranscodePermissions {
            video: true,
            audio: true,
        },
        EncoderOptions::default(),
    );
    assert!(!job.copies_video(), "the test job transcodes video");
    job
}

#[test]
fn the_gpu_takes_h264_transcodes_it_can_encode() {
    let job = transcode(job("aac", "aac"));
    let chain = BackendChain::new(FallbackPolicy::Fail, test_gpu(4096, Some(2)), None);
    let selection = chain.select(&job);
    assert_eq!(selection.chosen, Some(BackendKind::Gpu));
    assert!(
        selection.declines[0].reason.contains("transcoded"),
        "the remuxer first: {}",
        selection.declines[0].reason
    );
}

/// A transcode of a 10-bit HEVC source.
fn hevc_10_bit_transcode() -> EncodingJob {
    let mut source = job("aac", "aac");
    let video = &mut source.media_source.streams[0];
    video.codec = Some("hevc".to_owned());
    video.video.pixel_format = Some("yuv420p10le".to_owned());
    transcode(source)
}

#[test]
fn the_gpu_takes_hevc_transcodes_it_can_decode() {
    let job = hevc_10_bit_transcode();
    let without = BackendChain::new(FallbackPolicy::Fail, test_gpu(4096, Some(2)), None);
    assert_eq!(
        without.select(&job).declines[1].reason,
        "the device does not decode hevc Main 10 10-bit at 1920x1088 (Test GPU)"
    );
    let GpuAvailability::Found(mut capabilities) = test_gpu(4096, Some(2)) else {
        unreachable!("the test GPU is found");
    };
    let mut hevc = capabilities.codecs[0].clone();
    hevc.profile = CodecProfile::HevcMain10;
    capabilities.codecs.push(hevc);
    let with = BackendChain::new(
        FallbackPolicy::Fail,
        GpuAvailability::Found(capabilities),
        None,
    );
    assert_eq!(with.select(&job).chosen, Some(BackendKind::Gpu));
}

#[test]
fn the_gpu_declines_what_it_cannot_do() {
    let decline = |gpu: GpuAvailability, job: &EncodingJob| {
        let selection = BackendChain::new(FallbackPolicy::Fail, gpu, None).select(job);
        assert_eq!(selection.chosen, None, "nothing takes it");
        selection.declines[1].reason.clone()
    };
    let transcoded = transcode(job("aac", "aac"));
    assert_eq!(
        decline(test_gpu(4096, None), &transcoded),
        "the device does not encode (Test GPU)"
    );
    assert_eq!(
        decline(test_gpu(1088, Some(2)), &transcoded),
        "the device does not decode h264 High 8-bit at 1920x1088 (Test GPU)"
    );
    assert_eq!(
        decline(test_gpu(4096, Some(2)), &transcode(job("truehd", "aac"))),
        "truehd audio is not decoded natively (Test GPU)"
    );
    let mut progressive = transcoded;
    progressive.transcoding = TranscodingJobKind::Progressive;
    assert_eq!(
        decline(test_gpu(4096, Some(2)), &progressive),
        "the GPU pipeline makes HLS segments only (Test GPU)"
    );
}

/// A 1280-wide transcode of the H.264 test source for a client asking
/// for `codecs` in that order, the server allowed what `encoders` allows.
fn asking(codecs: &str, encoders: EncoderOptions) -> EncodingJob {
    let mut request = job("aac", "aac").request;
    request.video_codec = Some(codecs.to_owned());
    request.max_width = Some(1280);
    request.video_bit_rate = Some(4_000_000);
    EncodingJob::new(
        request,
        job("aac", "aac").media_source,
        true,
        TranscodingJobKind::Hls,
        "m3u8",
        TranscodePermissions {
            video: true,
            audio: true,
        },
        encoders,
    )
}

fn all_codecs() -> EncoderOptions {
    EncoderOptions {
        allow_hevc_encoding: true,
        allow_av1_encoding: true,
        ..EncoderOptions::default()
    }
}

/// `prefer_gpu` on a client asking for `codecs`: the codec chosen.
fn preferred(chain: &BackendChain, codecs: &str, encoders: EncoderOptions) -> String {
    let rebuild = |codec: &str| {
        let first = foxden_media::encoding_request::with_first(codecs, codec);
        asking(&first, encoders)
    };
    chain
        .prefer_gpu(asking(codecs, encoders), encoders, rebuild)
        .output_video_codec
        .unwrap_or_default()
}

#[test]
fn the_codec_the_gpu_encodes_comes_first() {
    // The test GPU encodes H.264 only.
    let gpu = BackendChain::new(FallbackPolicy::Ffmpeg, test_gpu(4096, Some(2)), None);
    assert_eq!(preferred(&gpu, "av1,hevc,h264", all_codecs()), "h264");
    assert_eq!(preferred(&gpu, "h264,hevc", all_codecs()), "h264");
    let hevc_only = EncoderOptions {
        allow_av1_encoding: false,
        ..all_codecs()
    };
    assert_eq!(preferred(&gpu, "hevc,av1,h264", hevc_only), "h264");
    // No GPU codec in the list, or no encoding GPU: the client's order,
    // among the codecs the server may encode.
    assert_eq!(preferred(&gpu, "av1,hevc", all_codecs()), "av1");
    let decode_only = BackendChain::new(FallbackPolicy::Ffmpeg, test_gpu(4096, None), None);
    assert_eq!(
        preferred(&decode_only, "av1,hevc,h264", all_codecs()),
        "av1"
    );
    assert_eq!(
        preferred(&decode_only, "av1,hevc,h264", EncoderOptions::default()),
        "h264",
        "AV1 and HEVC not allowed"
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
