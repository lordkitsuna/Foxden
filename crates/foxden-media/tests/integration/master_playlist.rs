//! The master playlist of remuxes, line by line.

use std::collections::BTreeMap;

use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TrickplayInfo;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MasterPlaylist;
use foxden_media::MediaSource;
use foxden_media::RemuxSource;
use foxden_media::bitstream_options::BitstreamOption;
use foxden_media::bitstream_options::BitstreamOptions;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::master_playlist::ClientNetwork;
use foxden_media::master_playlist::ExtraEntry;
use foxden_media::master_playlist::ExtraVariant;
use foxden_media::master_playlist::SdrCodec;
use foxden_media::transcoding_job::TranscodingJobKind;
use uuid::Uuid;

const URL: &str = "main.m3u8?MediaSourceId=abc";

fn video(codec: &str, profile: &str, level: f64) -> MediaStream {
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some(codec.to_owned());
    video.profile = Some(profile.to_owned());
    video.level = Some(level);
    video.bit_rate = Some(8_000_000);
    video.video.width = Some(3840);
    video.video.height = Some(2160);
    video.video.average_frame_rate = Some(23.976);
    video
}

fn audio(codec: &str) -> MediaStream {
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some(codec.to_owned());
    audio.audio.channels = Some(6);
    audio.bit_rate = Some(640_000);
    audio
}

fn job(streams: Vec<MediaStream>, request: EncodingRequest) -> EncodingJob {
    job_with(streams, request, EncoderOptions::default())
}

fn job_with(
    streams: Vec<MediaStream>,
    request: EncodingRequest,
    encoders: EncoderOptions,
) -> EncodingJob {
    let mut source = MediaSource::new("abc".to_owned());
    source.path = Some("/media/a.mkv".to_owned());
    source.container = Some("mkv".to_owned());
    source.run_time_ticks = Some(600_000_000);
    source.streams = streams;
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
        encoders,
    )
}

fn hdr_hevc() -> MediaStream {
    let mut stream = video("hevc", "Main 10", 153.0);
    stream.video.color_transfer = Some("smpte2084".to_owned());
    stream
}

/// The playlist with the extra entries `ExtraVariant::for_job` gives,
/// each URL naming its variant.
fn playlist_with_extras(
    job: &EncodingJob,
    encoders: EncoderOptions,
    network: ClientNetwork,
) -> String {
    let mut extras = Vec::new();
    for variant in ExtraVariant::for_job(job, encoders, network) {
        extras.push(ExtraEntry {
            variant,
            url: format!("{variant:?}"),
        });
    }
    MasterPlaylist {
        job,
        variant_url: URL,
        subtitle_titles: &BTreeMap::new(),
        access_token: "token",
        trickplay: &[],
        extras: &extras,
    }
    .to_playlist()
}

fn request() -> EncodingRequest {
    let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
    request.video_codec = Some("hevc,h264".to_owned());
    request.audio_codec = Some("aac,ac3,eac3".to_owned());
    request.media_source_id = Some("abc".to_owned());
    request
}

fn playlist(job: &EncodingJob, titles: &BTreeMap<i32, String>) -> String {
    MasterPlaylist {
        job,
        variant_url: URL,
        subtitle_titles: titles,
        access_token: "token",
        trickplay: &[],
        extras: &[],
    }
    .to_playlist()
}

#[test]
fn hevc_above_level_5_gets_a_level_5_entry() {
    let job = job(vec![video("hevc", "Main", 153.0), audio("ac3")], request());
    assert!(job.copies_video() && job.copies_audio(), "{job:?}");
    let bitrate = job.total_output_bitrate();
    let entry = |level: i32| {
        format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={bitrate},AVERAGE-BANDWIDTH={bitrate},VIDEO-RANGE=SDR,\
             CODECS=\"hvc1.1.4.L{level}.B0,ac-3\",RESOLUTION=3840x2160,FRAME-RATE=23.976\n{URL}\n"
        )
    };
    let expected = format!("#EXTM3U\n{}{}", entry(153), entry(150));
    assert_eq!(playlist(&job, &BTreeMap::new()), expected);
}

#[test]
fn h264_and_aac() {
    let job = job(vec![video("h264", "High", 41.0), audio("aac")], request());
    let text = playlist(&job, &BTreeMap::new());
    assert!(
        text.contains(",CODECS=\"avc1.640029,mp4a.40.2\","),
        "{text}"
    );
    assert_eq!(text.matches("#EXT-X-STREAM-INF").count(), 1, "{text}");
    assert!(
        RemuxSource::serves(&job),
        "H.264 and AAC in MPEG-TS: {job:?}"
    );
    let truehd = self::job(
        vec![video("h264", "High", 41.0), audio("truehd")],
        request(),
    );
    assert!(
        !truehd.copies_audio() && !RemuxSource::serves(&truehd),
        "TrueHD needs a transcode: {truehd:?}"
    );
    let mut flac_request = request();
    flac_request.audio_codec = Some("flac".to_owned());
    let flac = self::job(
        vec![video("h264", "High", 41.0), audio("flac")],
        flac_request.clone(),
    );
    assert!(
        flac.copies_audio() && !RemuxSource::serves(&flac),
        "not in MPEG-TS"
    );
    flac_request.segment_container = Some("MP4".to_owned());
    let flac = self::job(
        vec![video("h264", "High", 41.0), audio("flac")],
        flac_request,
    );
    assert!(RemuxSource::serves(&flac), "in fMP4");
}

#[test]
fn dolby_vision_profile_8_1_is_pq_with_supplemental_codecs() {
    let mut stream = video("hevc", "Main 10", 153.0);
    stream.video.color_transfer = Some("smpte2084".to_owned());
    stream.video.dolby_vision = Some(DolbyVisionConfig {
        version_major: 1,
        version_minor: 0,
        profile: 8,
        level: 6,
        rpu_present: 1,
        el_present: 0,
        bl_present: 1,
        bl_signal_compatibility_id: 1,
    });
    let job = job(vec![stream, audio("eac3")], request());
    let text = playlist(&job, &BTreeMap::new());
    assert!(
        text.contains(
            ",VIDEO-RANGE=PQ,CODECS=\"hvc1.2.4.L153.B0,ec-3\",\
             SUPPLEMENTAL-CODECS=\"dvh1.08.06/db1p\",RESOLUTION="
        ),
        "{text}"
    );
    assert_eq!(
        text.matches("#EXT-X-STREAM-INF").count(),
        1,
        "HDR: no 5.0 entry"
    );
}

#[test]
fn a_copy_dropping_dolby_vision_names_its_hdr10_plus() {
    // Profile 7 with HDR10+, for a client without Dolby Vision: the copy
    // strips the RPU and keeps HDR10+ (`IsDoviRemoved`).
    let mut stream = hdr_hevc();
    stream.video.hdr10_plus_present = Some(true);
    stream.video.dolby_vision = Some(DolbyVisionConfig {
        version_major: 1,
        version_minor: 0,
        profile: 7,
        level: 6,
        rpu_present: 1,
        el_present: 1,
        bl_present: 1,
        bl_signal_compatibility_id: 6,
    });
    let mut request = request();
    request.video_range_type = Some("SDR,HDR10,HDR10Plus".to_owned());
    let mut job = job(vec![stream, audio("eac3")], request);
    // A copy, whatever the copy decision says (its own tests cover it).
    job.output_video_codec = Some("copy".to_owned());
    job.bitstream_options =
        BitstreamOptions::from_options(&[BitstreamOption::HevcMetadataRemoveDovi]);
    let text = playlist(&job, &BTreeMap::new());
    assert!(
        text.contains(",SUPPLEMENTAL-CODECS=\"hvc1.2.4.L153.B0/cdm4\","),
        "{text}"
    );
    // An ffmpeg that cannot strip the RPU keeps it: no HDR10+ string, and
    // none for Dolby Vision with an enhancement layer either.
    job.bitstream_options = BitstreamOptions::default();
    let text = playlist(&job, &BTreeMap::new());
    assert!(!text.contains("SUPPLEMENTAL-CODECS"), "{text}");
}

#[test]
fn copied_hdr_video_gets_sdr_entries() {
    let streams = || vec![hdr_hevc(), audio("eac3")];
    let job = job(streams(), request());
    assert!(job.copies_video(), "{job:?}");
    let default = EncoderOptions::default();
    assert_eq!(
        ExtraVariant::for_job(&job, default, ClientNetwork::Local),
        [ExtraVariant::Sdr(SdrCodec::H264)],
        "H.264 always, HEVC only when allowed"
    );
    let allowed = EncoderOptions {
        allow_hevc_encoding: true,
        allow_av1_encoding: true,
        ..EncoderOptions::default()
    };
    let job = job_with(streams(), request(), allowed);
    let text = playlist_with_extras(&job, allowed, ClientNetwork::Local);
    let bitrate = job.total_output_bitrate();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7, "{text}");
    assert!(lines[1].contains(",VIDEO-RANGE=PQ,"), "{text}");
    let sdr = format!(
        "#EXT-X-STREAM-INF:BANDWIDTH={bitrate},AVERAGE-BANDWIDTH={bitrate},VIDEO-RANGE=SDR,CODECS=\""
    );
    assert!(
        lines[3].starts_with(&sdr) && lines[3].contains("hvc1."),
        "{text}"
    );
    assert_eq!(lines[4], "Sdr(Hevc)");
    assert!(
        lines[5].starts_with(&sdr) && lines[5].contains("avc1."),
        "{text}"
    );
    assert_eq!(lines[6], "Sdr(H264)");
}

#[test]
fn sdr_video_gets_no_sdr_entries() {
    let job = job(vec![video("hevc", "Main", 120.0), audio("aac")], request());
    let allowed = EncoderOptions {
        allow_hevc_encoding: true,
        ..EncoderOptions::default()
    };
    assert_eq!(
        ExtraVariant::for_job(&job, allowed, ClientNetwork::Remote),
        []
    );
}

#[test]
fn remote_adaptive_transcodes_get_two_lower_entries() {
    let mut asked = request();
    asked.video_codec = Some("h264".to_owned());
    asked.audio_codec = Some("aac".to_owned());
    asked.video_bit_rate = Some(3_000_000);
    asked.enable_adaptive_bitrate_streaming = true;
    let streams = || vec![video("hevc", "Main", 120.0), audio("ac3")];
    let job = job(streams(), asked.clone());
    assert!(!job.copies_video() && !job.copies_audio(), "{job:?}");
    let total = job.total_output_bitrate();
    let variation = if total >= 3_000_000 {
        1_000_000
    } else {
        500_000
    };
    let encoders = EncoderOptions::default();
    assert_eq!(
        ExtraVariant::for_job(&job, encoders, ClientNetwork::Remote),
        [
            ExtraVariant::LowerBitrate {
                video_bitrate: 3_000_000 - variation,
                bandwidth: total - variation,
            },
            ExtraVariant::LowerBitrate {
                video_bitrate: 3_000_000 - 2 * variation,
                bandwidth: total - 2 * variation,
            },
        ]
    );
    let text = playlist_with_extras(&job, encoders, ClientNetwork::Remote);
    let low = total - 2 * variation;
    assert!(
        text.contains(&format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={low},AVERAGE-BANDWIDTH={low},"
        )),
        "{text}"
    );
    assert_eq!(
        ExtraVariant::for_job(&job, encoders, ClientNetwork::Local),
        [],
        "not within the local network"
    );
    asked.enable_adaptive_bitrate_streaming = false;
    let job = self::job(streams(), asked);
    assert_eq!(
        ExtraVariant::for_job(&job, encoders, ClientNetwork::Remote),
        [],
        "only when asked"
    );
}

#[test]
fn text_subtitles_form_a_group() {
    let mut forced = MediaStream::new(2, MediaStreamType::Subtitle);
    forced.codec = Some("subrip".to_owned());
    forced.language = Some("eng".to_owned());
    forced.flags.is_forced = true;
    let mut plain = MediaStream::new(3, MediaStreamType::Subtitle);
    plain.codec = Some("ass".to_owned());
    let mut image = MediaStream::new(4, MediaStreamType::Subtitle);
    image.codec = Some("PGSSUB".to_owned());
    let streams = vec![
        video("h264", "High", 41.0),
        audio("aac"),
        forced,
        plain,
        image,
    ];
    let mut request = request();
    request.subtitle_method = SubtitleDeliveryMethod::Hls;
    request.subtitle_stream_index = Some(3);
    let titles = BTreeMap::from([(2, "English - Forced - SUBRIP".to_owned())]);
    let text = playlist(&job(streams.clone(), request.clone()), &titles);
    let media = |name: &str, default: &str, forced: &str, index: i32, language: &str| {
        format!(
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{name}\",DEFAULT={default},\
             FORCED={forced},AUTOSELECT=YES,URI=\"abc/Subtitles/{index}/subtitles.m3u8?\
             SegmentLength=30&ApiKey=token\",LANGUAGE=\"{language}\"\n"
        )
    };
    let expected_head = format!(
        "#EXTM3U\n{}{}#EXT-X-STREAM-INF:",
        media("English - Forced - SUBRIP", "NO", "YES", 2, "eng"),
        media("", "YES", "NO", 3, "Unknown"),
    );
    assert!(text.starts_with(&expected_head), "{text}");
    assert!(text.contains(",SUBTITLES=\"subs\"\nmain.m3u8"), "{text}");
    request.subtitle_method = SubtitleDeliveryMethod::External;
    let text = playlist(&job(streams.clone(), request.clone()), &titles);
    assert!(!text.contains("SUBTITLES"), "external delivery: {text}");
    request.enable_subtitles_in_manifest = true;
    let text = playlist(&job(streams, request), &titles);
    assert!(text.contains("DEFAULT=NO,FORCED=NO"), "{text}");
    assert!(!text.contains("DEFAULT=YES"), "only Hls delivery selects");
}

/// A transcode names its video codec too (Chrome and Safari's native HLS
/// trust CODECS: without the video entry they play the sound only): the
/// first profile and the level asked for, capped at 5.1 for H.264.
#[test]
fn transcodes_name_the_video_codec_they_encode() {
    let mut asked = request();
    asked.video_codec = Some("h264".to_owned());
    for (name, value) in [("h264-profile", "high,main"), ("h264-level", "52")] {
        asked
            .stream_options
            .insert(name.to_owned(), value.to_owned());
    }
    let job = job(vec![video("hevc", "Main 10", 153.0), audio("aac")], asked);
    assert!(!job.copies_video() && job.copies_audio(), "{job:?}");
    let text = playlist(&job, &BTreeMap::new());
    assert!(
        text.contains(",CODECS=\"avc1.640033,mp4a.40.2\","),
        "{text}"
    );

    let mut plain = request();
    plain.video_codec = Some("h264".to_owned());
    let job = self::job(vec![video("hevc", "Main 10", 153.0), audio("aac")], plain);
    let text = playlist(&job, &BTreeMap::new());
    assert!(
        text.contains(",CODECS=\"avc1.") && text.contains("29,mp4a.40.2\","),
        "level 4.1 when none is asked: {text}"
    );
}

#[test]
fn trickplay_sets_follow_the_variants() {
    let job = job(vec![video("h264", "High", 41.0), audio("aac")], request());
    let info = TrickplayInfo {
        item_id: ItemId::from_uuid(Uuid::from_u128(1)),
        width: 320,
        height: 134,
        tile_width: 10,
        tile_height: 10,
        thumbnail_count: 600,
        interval: 10_000,
        bandwidth: 13_457,
    };
    let titles = BTreeMap::new();
    let text = MasterPlaylist {
        job: &job,
        variant_url: URL,
        subtitle_titles: &titles,
        access_token: "token",
        trickplay: &[info],
        extras: &[],
    }
    .to_playlist();
    assert!(
        text.ends_with(
            "\n#EXT-X-IMAGE-STREAM-INF:BANDWIDTH=13457,RESOLUTION=320x134,CODECS=\"jpeg\",\
             URI=\"Trickplay/320/tiles.m3u8?MediaSourceId=abc&ApiKey=token\"\n"
        ),
        "{text}"
    );
}
