//! Video copies that carry Dolby Vision or HDR10+ (P12.3b2): the copy
//! decision with and without an ffmpeg that can drop the metadata, the
//! Dolby Vision tags, the removal filters, and the native remuxer leaving
//! removals to ffmpeg.

use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::bitstream_options::BitstreamOptions;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::hdr_metadata_removal::HdrMetadataRemoval;
use foxden_media::remux_source::RemuxSource;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_media::video_arguments::VideoArguments;
use foxden_media::video_encoding_settings::VideoEncodingSettings;

/// HEVC Main 10 in PQ with Dolby Vision `profile` and base layer
/// compatibility `compatibility`.
fn dovi(profile: i32, compatibility: i32) -> MediaStream {
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("hevc".to_owned());
    video.profile = Some("Main 10".to_owned());
    video.video.width = Some(3840);
    video.video.height = Some(2160);
    video.video.nal_length_size = Some("4".to_owned());
    video.video.color_transfer = Some("smpte2084".to_owned());
    video.video.color_primaries = Some("bt2020".to_owned());
    video.video.dolby_vision = Some(DolbyVisionConfig {
        profile,
        level: 6,
        rpu_present: 1,
        el_present: i32::from(profile == 7),
        bl_present: 1,
        bl_signal_compatibility_id: compatibility,
        ..DolbyVisionConfig::default()
    });
    video
}

/// A job for a client playing HEVC in `range_types`, with an ffmpeg
/// that has `options`.
fn job(
    stream: MediaStream,
    range_types: &str,
    kind: TranscodingJobKind,
    options: BitstreamOptions,
) -> EncodingJob {
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("hevc".to_owned());
    request.audio_codec = Some("aac".to_owned());
    request.video_range_type = Some(range_types.to_owned());
    request.segment_container = Some("mp4".to_owned());
    let mut source = MediaSource::new("abc".to_owned());
    source.container = Some("mkv".to_owned());
    source.run_time_ticks = Some(600_000_000);
    source.streams = vec![stream];
    let encoders = EncoderOptions {
        bitstream_options: options,
        ..EncoderOptions::default()
    };
    let permissions = TranscodePermissions {
        video: true,
        audio: true,
    };
    EncodingJob::new(request, source, true, kind, "m3u8", permissions, encoders)
}

fn arguments(job: &EncodingJob) -> VideoArguments<'_> {
    VideoArguments {
        job,
        settings: VideoEncodingSettings::default(),
        ffmpeg_version: &[7, 1, 4],
    }
}

fn hls(job: &EncodingJob) -> String {
    arguments(job).hls(6, false, "mp4").join(" ")
}

const ALL: fn() -> BitstreamOptions = BitstreamOptions::all;

#[test]
fn dolby_vision_players_get_dolby_vision_tags() {
    let profile_8_1 = job(dovi(8, 1), "SDR,HDR10,DOVI", TranscodingJobKind::Hls, ALL());
    assert!(profile_8_1.copies_video());
    assert_eq!(
        hls(&profile_8_1),
        "-codec:v:0 copy -tag:v:0 dvh1 -strict -2 -bsf:v hevc_mp4toannexb -start_at_zero"
    );
    assert_eq!(
        RemuxSource::check(&profile_8_1),
        Ok(()),
        "nothing to remove: native"
    );
    let profile_8_4 = job(dovi(8, 4), "SDR,HLG,DOVI", TranscodingJobKind::Hls, ALL());
    assert!(
        hls(&profile_8_4).starts_with("-codec:v:0 copy -tag:v:0 hvc1 -strict -2 "),
        "8.4 as Dolby's samples: {}",
        hls(&profile_8_4)
    );
    let hdr10_player = job(dovi(8, 1), "SDR,HDR10", TranscodingJobKind::Hls, ALL());
    assert!(
        hls(&hdr10_player).starts_with("-codec:v:0 copy -tag:v:0 hvc1 -bsf:v hevc_mp4toannexb "),
        "the HDR10 base layer, plain hvc1: {}",
        hls(&hdr10_player)
    );
}

#[test]
fn an_enhancement_layer_is_dropped_for_hdr10_players() {
    let removed = job(dovi(7, 6), "SDR,HDR10", TranscodingJobKind::Hls, ALL());
    assert!(
        removed.copies_video(),
        "ffmpeg can drop the Dolby Vision layer"
    );
    assert_eq!(
        hls(&removed),
        "-codec:v:0 copy -tag:v:0 hvc1 -bsf:v hevc_mp4toannexb,hevc_metadata=remove_dovi=1 -start_at_zero"
    );
    let declined = RemuxSource::check(&removed).expect_err("only ffmpeg removes metadata");
    assert!(declined.contains("dynamic HDR metadata"), "{declined}");

    let no_ffmpeg = job(
        dovi(7, 6),
        "SDR,HDR10",
        TranscodingJobKind::Hls,
        BitstreamOptions::default(),
    );
    assert!(
        !no_ffmpeg.copies_video(),
        "without the filters the video is encoded"
    );

    let progressive = job(
        dovi(7, 6),
        "SDR,HDR10",
        TranscodingJobKind::Progressive,
        ALL(),
    );
    let words = arguments(&progressive)
        .progressive("copy", "mp4", EncoderPreset::Superfast)
        .join(" ");
    assert!(
        words.contains("-bsf:v hevc_metadata=remove_dovi=1"),
        "progressive copies drop it too (a correction): {words}"
    );
    assert!(!words.contains("mp4toannexb"), "{words}");
}

#[test]
fn hdr10_plus_is_dropped_for_dolby_vision_players() {
    let mut stream = dovi(8, 1);
    stream.video.hdr10_plus_present = Some(true);
    let removed = job(stream, "SDR,HDR10,DOVI", TranscodingJobKind::Hls, ALL());
    assert!(removed.copies_video());
    assert_eq!(
        hls(&removed),
        "-codec:v:0 copy -tag:v:0 dvh1 -strict -2 -bsf:v hevc_mp4toannexb,hevc_metadata=remove_hdr10plus=1 -start_at_zero"
    );
}

#[test]
fn jellyfin_ffmpeg_runs_every_removal_filter() {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || std::path::PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        std::path::PathBuf::from,
    );
    if !dir.join("ffmpeg").exists() {
        return;
    }
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media/hevc_dovi_p8.mp4");
    let stream = dovi(8, 1);
    let strip_only = BitstreamOptions::from_options(&[
        foxden_media::bitstream_options::BitstreamOption::DoviRpuStrip,
    ]);
    for (removal, options) in [
        (HdrMetadataRemoval::Dovi, ALL()),
        (HdrMetadataRemoval::Dovi, strip_only),
        (HdrMetadataRemoval::Hdr10Plus, ALL()),
    ] {
        let filter = removal.filter(&stream, options).expect("a filter");
        let chain = format!("hevc_mp4toannexb,{filter}");
        let output = std::process::Command::new(dir.join("ffmpeg"))
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(&fixture)
            .args(["-c:v", "copy", "-bsf:v", &chain, "-f", "null", "-"])
            .output()
            .expect("ffmpeg runs");
        assert!(
            output.status.success(),
            "{chain}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
