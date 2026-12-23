//! Which jobs the GPU transcode takes (`GpuTranscode::check`) and the
//! encode it makes of them (`gpu_encode_settings::encode_settings`).

use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_gpu::FrameRate;
use foxden_gpu::RateControl;
use foxden_gpu::VideoColour;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::gpu_encode::GpuOutputCodec;
use foxden_media::gpu_encode_settings;
use foxden_media::gpu_transcode::GpuTranscode;
use foxden_media::transcoding_job::TranscodingJobKind;

const FILM: FrameRate = FrameRate {
    numerator: 24,
    denominator: 1,
};

/// The source's streams: 1080p 8-bit 4:2:0 progressive `video` and
/// stereo `audio`.
fn streams(video: &str, audio: &str) -> Vec<MediaStream> {
    let mut picture = MediaStream::new(0, MediaStreamType::Video);
    picture.codec = Some(video.to_owned());
    picture.bit_rate = Some(8_000_000);
    picture.bit_depth = Some(8);
    picture.video.width = Some(1920);
    picture.video.height = Some(1080);
    picture.video.pixel_format = Some("yuv420p".to_owned());
    picture.video.real_frame_rate = Some(24.0);
    picture.video.average_frame_rate = Some(24.0);
    let mut sound = MediaStream::new(1, MediaStreamType::Audio);
    sound.codec = Some(audio.to_owned());
    sound.bit_rate = Some(128_000);
    sound.audio.channels = Some(2);
    vec![picture, sound]
}

/// An HLS job for an MP4 of `streams`, the client taking H.264 at
/// 1280 wide and 4 Mbit/s, and AAC in fMP4 segments.
fn job_of(streams: Vec<MediaStream>, change: impl FnOnce(&mut EncodingRequest)) -> EncodingJob {
    let mut source = MediaSource::new("abc".to_owned());
    source.container = Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned());
    source.run_time_ticks = Some(600_000_000);
    source.streams = streams;
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("h264".to_owned());
    request.audio_codec = Some("aac".to_owned());
    request.media_source_id = Some("abc".to_owned());
    request.max_width = Some(1280);
    request.video_bit_rate = Some(4_000_000);
    request.segment_container = Some("mp4".to_owned());
    change(&mut request);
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

fn job() -> EncodingJob {
    job_of(streams("h264", "aac"), |_| {})
}

#[test]
fn h264_transcodes_with_copied_audio_are_taken() {
    assert_eq!(GpuTranscode::check(&job()), Ok(()));
    let mut ts = job_of(streams("h264", "aac"), |request| {
        request.segment_container = Some("ts".to_owned());
    });
    assert_eq!(GpuTranscode::check(&ts), Ok(()));
    ts.audio_stream = None;
    assert_eq!(GpuTranscode::check(&ts), Ok(()), "video alone");
}

#[test]
fn hevc_sdr_transcodes_are_taken() {
    assert_eq!(
        GpuTranscode::check(&job_of(streams("hevc", "aac"), |_| {})),
        Ok(())
    );
    let mut ten_bit = streams("hevc", "aac");
    ten_bit[0].video.pixel_format = Some("yuv420p10le".to_owned());
    ten_bit[0].video.color_transfer = Some("bt709".to_owned());
    assert_eq!(
        GpuTranscode::check(&job_of(ten_bit, |_| {})),
        Ok(()),
        "10-bit SDR"
    );
}

#[test]
fn dolby_vision_with_a_compatible_base_layer_is_taken() {
    for (profile, compatibility) in [(8, 1), (8, 4), (8, 2), (7, 6)] {
        let mut dolby_vision = streams("hevc", "aac");
        dolby_vision[0].video.pixel_format = Some("yuv420p10le".to_owned());
        dolby_vision[0].video.color_transfer = Some("smpte2084".to_owned());
        dolby_vision[0].video.dolby_vision = Some(DolbyVisionConfig {
            profile,
            bl_signal_compatibility_id: compatibility,
            rpu_present: 1,
            bl_present: 1,
            ..DolbyVisionConfig::default()
        });
        assert_eq!(
            GpuTranscode::check(&job_of(dolby_vision, |_| {})),
            Ok(()),
            "profile {profile}.{compatibility} through its base layer"
        );
    }
}

#[test]
fn hdr_hevc_transcodes_are_taken_to_tone_map() {
    for transfer in ["smpte2084", "arib-std-b67"] {
        let mut hdr = streams("hevc", "aac");
        hdr[0].video.pixel_format = Some("yuv420p10le".to_owned());
        hdr[0].video.color_transfer = Some(transfer.to_owned());
        assert_eq!(
            GpuTranscode::check(&job_of(hdr, |_| {})),
            Ok(()),
            "{transfer} HEVC is taken"
        );
    }
}

#[test]
fn other_jobs_are_declined_with_reasons() {
    let declined = |job: &EncodingJob, reason: &str| {
        let error = GpuTranscode::check(job).expect_err(reason);
        assert!(error.contains(reason), "{error} (expected {reason})");
    };
    let copy = job_of(streams("h264", "aac"), |request| {
        request.max_width = None;
        request.video_bit_rate = Some(100_000_000);
    });
    assert!(copy.copies_video(), "the test job copies");
    declined(&copy, "copied");
    declined(
        &job_of(streams("mpeg2video", "aac"), |_| {}),
        "mpeg2video video",
    );
    let mut profile_5 = streams("hevc", "aac");
    profile_5[0].video.pixel_format = Some("yuv420p10le".to_owned());
    profile_5[0].video.dolby_vision = Some(DolbyVisionConfig {
        profile: 5,
        bl_signal_compatibility_id: 0,
        rpu_present: 1,
        bl_present: 1,
        ..DolbyVisionConfig::default()
    });
    declined(
        &job_of(profile_5.clone(), |_| {}),
        "Dolby Vision without a compatible base layer",
    );
    // A record without the RPU flag reads as SDR to the range rules; its
    // profile still declines it.
    let record = profile_5[0].video.dolby_vision.as_mut().expect("a record");
    record.rpu_present = 0;
    declined(&job_of(profile_5, |_| {}), "Dolby Vision without");
    let mut high_422 = streams("hevc", "aac");
    high_422[0].video.pixel_format = Some("yuv422p10le".to_owned());
    declined(&job_of(high_422, |_| {}), "yuv422p10le");
    declined(
        &job_of(streams("h264", "truehd"), |_| {}),
        "is not decoded natively",
    );
    let mut interlaced = streams("h264", "aac");
    interlaced[0].video.is_interlaced = true;
    declined(&job_of(interlaced, |_| {}), "interlaced");
    let mut deep = streams("h264", "aac");
    deep[0].video.pixel_format = Some("yuv420p10le".to_owned());
    declined(&job_of(deep, |_| {}), "yuv420p10le");
    let mut no_video = job();
    no_video.video_stream = None;
    declined(&no_video, "no video");
    for codec in ["av1", "vp9"] {
        let mut odd = streams(codec, "aac");
        odd[0].video.height = Some(803);
        declined(&job_of(odd, |_| {}), "odd size");
    }
}

#[test]
fn the_encode_follows_the_job() {
    let job = job();
    let settings =
        gpu_encode_settings::encode_settings(&job, FILM, VideoColour::BT709).expect("settings");
    assert_eq!((settings.width, settings.height), (1280, 720));
    let bitrate = u64::try_from(job.output_video_bitrate.expect("a bitrate")).expect("positive");
    assert_eq!(
        settings.rate_control,
        RateControl::VariableBitrate {
            average_bits_per_second: bitrate,
            max_bits_per_second: bitrate,
        }
    );
    assert_eq!(settings.keyframe_interval, 240, "ten seconds");
    assert_eq!(settings.colour, VideoColour::BT709);
}

#[test]
fn frame_rate_changes_stay_with_ffmpeg() {
    let job = job_of(streams("h264", "aac"), |request| {
        request.max_framerate = Some(12.0);
    });
    let error = gpu_encode_settings::encode_settings(&job, FILM, VideoColour::BT709)
        .expect_err("12 fps from 24");
    assert!(error.contains("frame rate"), "{error}");
}

#[test]
fn hevc_and_av1_output_are_taken_and_vp9_output_declined() {
    for (name, codec) in [
        ("hevc", GpuOutputCodec::Hevc),
        ("h265", GpuOutputCodec::Hevc),
        ("av1", GpuOutputCodec::Av1),
    ] {
        let job = job_of(streams("h264", "aac"), |request| {
            request.video_codec = Some(name.to_owned());
        });
        assert_eq!(
            gpu_encode_settings::output_codec(&job),
            Ok(codec),
            "{name} out"
        );
    }
    // `h265` jobs stop at packaging (as copies do), so they go to ffmpeg.
    for name in ["hevc", "av1"] {
        let job = job_of(streams("h264", "aac"), |request| {
            request.video_codec = Some(name.to_owned());
        });
        assert_eq!(GpuTranscode::check(&job), Ok(()), "{name} out");
    }
    let av1_ts = job_of(streams("h264", "aac"), |request| {
        request.video_codec = Some("av1".to_owned());
        request.segment_container = Some("ts".to_owned());
    });
    let error = GpuTranscode::check(&av1_ts).expect_err("AV1 in MPEG-TS");
    assert!(error.contains("MPEG-TS"), "{error}");
    let vp9 = job_of(streams("h264", "aac"), |request| {
        request.video_codec = Some("vp9".to_owned());
    });
    let error = GpuTranscode::check(&vp9).expect_err("VP9 out");
    assert!(error.contains("vp9 video is not encoded"), "{error}");
}

/// A job burning in a subtitle of `codec` (from a sidecar file when
/// `external`).
fn burning(codec: &str, external: bool) -> EncodingJob {
    burning_file(codec, external.then_some("/media/film.sup"))
}

/// A job burning in a subtitle of `codec`, from the sidecar `path` when
/// given.
fn burning_file(codec: &str, path: Option<&str>) -> EncodingJob {
    let mut all = streams("h264", "aac");
    let mut subtitle = MediaStream::new(2, MediaStreamType::Subtitle);
    subtitle.codec = Some(codec.to_owned());
    subtitle.is_external = path.is_some();
    subtitle.path = path.map(str::to_owned);
    all.push(subtitle);
    let job = job_of(all, |request| {
        request.subtitle_stream_index = Some(2);
        request.subtitle_method = SubtitleDeliveryMethod::Encode;
    });
    assert!(job.encodes_subtitle(), "{codec}: burnt in");
    assert!(job.subtitle_stream.is_some(), "{codec}: selected");
    job
}

#[test]
fn embedded_pgs_and_dvd_subtitles_are_burnt_in_others_declined() {
    for codec in ["PGSSUB", "dvdsub"] {
        assert_eq!(
            GpuTranscode::check(&burning(codec, false)),
            Ok(()),
            "{codec}"
        );
    }
    // Sidecar pictures and other picture codecs: ffmpeg.
    for (codec, external) in [("PGSSUB", true), ("dvbsub", false)] {
        let error = GpuTranscode::check(&burning(codec, external)).expect_err(codec);
        assert!(error.contains("subtitle"), "{codec}: {error}");
    }
}

#[test]
fn text_subtitles_burn_in_when_their_file_is_read_natively() {
    let taken = [
        ("subrip", None),
        ("ass", None),
        ("mov_text", None),
        ("subrip", Some("/media/film.en.srt")),
        ("ass", Some("/media/film.en.ASS")),
        ("webvtt", Some("/media/film.en.vtt")),
        // Matroska sidecars are extracted as embedded tracks are.
        ("subrip", Some("/media/film.en.mks")),
    ];
    for (codec, path) in taken {
        match GpuTranscode::check(&burning_file(codec, path)) {
            Ok(()) => {}
            // A host without fonts leaves text to ffmpeg.
            Err(error) => assert!(error.contains("no fonts"), "{codec} {path:?}: {error}"),
        }
    }
    let error = GpuTranscode::check(&burning_file("sami", Some("/media/film.en.smi")))
        .expect_err("SAMI is converted by ffmpeg");
    assert!(error.contains("subtitle"), "{error}");
}
