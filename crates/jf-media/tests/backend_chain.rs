//! The backend chain: native remux first, ffmpeg as the fallback, the
//! `Fail` policy, and the reasons each backend gives.

use jf_core::ItemId;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_media::EncodingJob;
use jf_media::EncodingRequest;
use jf_media::MediaSource;
use jf_media::backend_chain::BackendChain;
use jf_media::backend_chain::FallbackPolicy;
use jf_media::encoding_job::EncoderOptions;
use jf_media::encoding_job::TranscodePermissions;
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
    let chain = BackendChain::new(FallbackPolicy::Ffmpeg, None);
    let selection = chain.select(&job("aac", "aac"));
    assert_eq!(selection.chosen, Some(BackendKind::NativeRemux));
    assert!(selection.declines.is_empty());
}

#[test]
fn transcodes_fall_back_to_ffmpeg() {
    let job = job("truehd", "aac");
    let with_ffmpeg = BackendChain::new(FallbackPolicy::Ffmpeg, Some("/usr/bin/ffmpeg".into()));
    let selection = with_ffmpeg.select(&job);
    assert_eq!(selection.chosen, Some(BackendKind::Ffmpeg));
    assert_eq!(selection.declines.len(), 1);
    assert_eq!(selection.declines[0].backend, BackendKind::NativeRemux);
    assert_eq!(
        selection.declines[0].reason,
        "the truehd audio is transcoded"
    );

    let without = BackendChain::new(FallbackPolicy::Ffmpeg, None).select(&job);
    assert_eq!(without.chosen, None, "no binary");
    assert_eq!(without.declines[1].reason, "no ffmpeg binary was found");

    let fail = BackendChain::new(FallbackPolicy::Fail, Some("/usr/bin/ffmpeg".into())).select(&job);
    assert_eq!(fail.chosen, None, "Fail leaves ffmpeg out");
    assert_eq!(fail.declines.len(), 1, "only the native backend was asked");
}

#[test]
fn policies_parse() {
    assert_eq!("fail".parse(), Ok(FallbackPolicy::Fail));
    assert_eq!("FFMPEG".parse(), Ok(FallbackPolicy::Ffmpeg));
    assert!("gpu".parse::<FallbackPolicy>().is_err(), "unknown");
}
