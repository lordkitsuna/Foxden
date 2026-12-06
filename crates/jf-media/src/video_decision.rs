//! The decision for a video source (`StreamBuilder.BuildVideoItem`).

use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::VideoType;

use crate::condition_processor::ConditionError;
use crate::container_helper;
use crate::device_profile::DirectPlayProfile;
use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::media_options::MediaOptions;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::stream_builder;
use crate::stream_info::SourceTranscoding;
use crate::stream_info::StreamInfo;
use crate::subtitle_decision;
use crate::subtitle_decision::SubtitleTarget;
use crate::transcode_reasons::TranscodeReasons;
use crate::transcoding_conditions;
use crate::transcoding_conditions::ConditionScope;
use crate::video_direct_play;
use crate::video_direct_play::DirectVideo;
use crate::video_direct_play::Eligibility;
use crate::video_direct_play::VideoStreams;
use crate::video_transcode;
use crate::video_transcode::StreamTarget;

/// `BuildVideoItem`: direct play or stream when a profile allows it,
/// else transcode with the best transcoding profile.
pub(crate) fn video_item<'s>(
    source: &'s MediaSource,
    options: &MediaOptions,
) -> Result<StreamInfo<'s>, ConditionError> {
    let profiles = &options.profile;
    let mut info = StreamInfo::new(source, ProfileType::Video);
    info.item_id = options.item_id;
    info.context = options.context;
    info.subtitle_stream_index = options.subtitle_stream_index.or_else(|| {
        subtitle_decision::default_subtitle_stream_index(source, &profiles.subtitle_profiles)
    });
    info.always_burn_in_subtitle_when_transcoding =
        options.always_burn_in_subtitle_when_transcoding;
    let audio = source.default_audio_stream(
        options
            .audio_stream_index
            .or(source.default_audio_stream_index),
    );
    info.audio_stream_index = audio.map(|audio| audio.index);
    let streams = VideoStreams {
        video: source.video_stream(),
        audio,
        audio_candidates: audio_candidates(source, audio, options),
        subtitle: info
            .subtitle_stream_index
            .and_then(|index| source.stream(MediaStreamType::Subtitle, index)),
    };
    let over_limit = stream_builder::is_bitrate_limit_exceeded(source, options.max_bitrate(false));
    let is_disc = matches!(source.video_type, Some(VideoType::Dvd | VideoType::BluRay));
    let eligibility = Eligibility {
        direct_play: options.enable_direct_play
            && (options.force_direct_play || !over_limit)
            && !is_disc,
        direct_stream: options.enable_direct_stream && (options.force_direct_stream || !over_limit),
    };
    let mut reasons = TranscodeReasons::NONE;
    if over_limit {
        reasons = TranscodeReasons::ContainerBitrateExceedsLimit;
    }
    let mut play_profile = None;
    if eligibility.direct_play || eligibility.direct_stream {
        let direct =
            video_direct_play::direct_play_profile(options, source, &streams, eligibility)?;
        reasons |= direct.reasons;
        if let Some(method) = direct.method {
            play_profile = direct.profile;
            apply_direct(&mut info, options, &streams, &direct, method)?;
        }
    }
    // Jellyfin sets the reasons only now, dropping what a direct stream
    // build added.
    info.transcode_reasons = reasons;
    if !matches!(
        info.play_method,
        PlayMethod::DirectStream | PlayMethod::DirectPlay
    ) {
        transcode(&mut info, options, &streams)?;
    }
    info.source_container = stream_builder::single_container(
        source.container.as_deref(),
        profiles,
        ProfileType::Video,
        play_profile,
    );
    Ok(info)
}

/// The audio tracks a decision may pick instead of the default: none
/// when the user or request chose one; all, the default ones, or those in
/// the preferred language, by where the default came from.
fn audio_candidates<'s>(
    source: &'s MediaSource,
    audio: Option<&'s MediaStream>,
    options: &MediaOptions,
) -> Vec<&'s MediaStream> {
    let mut candidates: Vec<&MediaStream> = audio.into_iter().collect();
    let preference = source.default_audio_index_source;
    if preference.user || options.audio_stream_index.is_some_and(|index| index >= 0) {
        return candidates;
    }
    let tracks = || {
        source
            .streams
            .iter()
            .filter(|stream| stream.kind == MediaStreamType::Audio)
    };
    let defaults = || tracks().filter(|stream| stream.flags.is_default);
    if preference == Default::default()
        && let Some(audio) = audio
    {
        candidates = if audio.flags.is_default {
            defaults().collect()
        } else {
            tracks().collect()
        };
    }
    if preference.language {
        let language = audio.and_then(|audio| audio.language.as_deref());
        candidates = tracks()
            .filter(|stream| stream.language.as_deref() == language)
            .collect();
        if preference.default {
            let in_language: Vec<&MediaStream> = candidates
                .iter()
                .copied()
                .filter(|stream| stream.flags.is_default)
                .collect();
            candidates = if in_language.is_empty() {
                defaults().collect()
            } else {
                in_language
            };
        }
    } else if preference.default {
        candidates = defaults().collect();
    }
    // Correction (ADR 0012): Jellyfin leaves the list empty when the
    // preference narrows it to default tracks and none is flagged, and
    // direct play then never checks the audio at all (its codec
    // included). The selected track is checked instead.
    if candidates.is_empty() {
        candidates = audio.into_iter().collect();
    }
    candidates
}

/// Sets up a direct play or direct stream.
fn apply_direct(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    streams: &VideoStreams<'_>,
    direct: &DirectVideo<'_>,
    method: PlayMethod,
) -> Result<(), ConditionError> {
    let source = info.media_source;
    let profile = direct.profile;
    info.play_method = method;
    let container = source.container.as_deref();
    info.container =
        stream_builder::single_container(container, &options.profile, ProfileType::Video, profile);
    info.video_codecs = video_codecs(streams.video);
    if method == PlayMethod::DirectPlay {
        // Jellyfin sets the sub protocol to http here, which it still is.
        if let Some(index) = direct
            .audio_stream_index
            .or(streams.audio.map(|audio| audio.index))
        {
            info.audio_stream_index = Some(index);
            let codec = source
                .stream(MediaStreamType::Audio, index)
                .and_then(|audio| audio.codec.clone());
            info.audio_codecs = codec.into_iter().collect();
        }
    } else {
        info.audio_stream_index = streams.audio.map(|audio| audio.index);
        direct_stream(info, options, streams, profile)?;
    }
    if let Some(subtitle) = streams.subtitle {
        let target = SubtitleTarget {
            play_method: method,
            container: profile.map(|profile| profile.container.as_str()),
            sub_protocol: None,
        };
        let chosen = subtitle_decision::subtitle_profile(
            source,
            subtitle,
            &options.profile.subtitle_profiles,
            target,
        );
        info.subtitle_delivery_method = chosen.method;
        info.subtitle_format = chosen.format;
    }
    Ok(())
}

fn video_codecs(video: Option<&MediaStream>) -> Vec<String> {
    video
        .and_then(|video| video.codec.clone())
        .into_iter()
        .collect()
}

/// `SetStreamInfoOptionsFromDirectPlayProfile` and the stream build for
/// a direct stream into the profile's container.
fn direct_stream(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    streams: &VideoStreams<'_>,
    profile: Option<&DirectPlayProfile>,
) -> Result<(), ConditionError> {
    let container = info.media_source.container.as_deref();
    let container =
        stream_builder::single_container(container, &options.profile, ProfileType::Video, profile);
    info.source_transcoding = Some(SourceTranscoding {
        container: container.clone(),
        sub_protocol: StreamProtocol::Http,
    });
    info.container = container;
    info.sub_protocol = StreamProtocol::Http;
    info.video_codecs = video_codecs(streams.video);
    let audio_codec = profile.and_then(|profile| profile.audio_codec.as_deref());
    info.audio_codecs = container_helper::split(audio_codec)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let target = StreamTarget {
        video: streams.video,
        audio: streams.audio,
        audio_candidates: &streams.audio_candidates,
        container: profile.map(|profile| profile.container.as_str()),
        video_codec: profile.and_then(|profile| profile.video_codec.as_deref()),
        audio_codec,
    };
    video_transcode::build_stream(info, options, &target)
}

/// Sets up a transcode with the best transcoding profile, if any.
fn transcode(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    streams: &VideoStreams<'_>,
) -> Result<(), ConditionError> {
    let source = info.media_source;
    let Some(profile) =
        video_transcode::transcoding_profile(source, options, streams.video, streams.audio)?
    else {
        return Ok(());
    };
    stream_builder::apply_transcoding_profile(info, profile);
    let target = StreamTarget {
        video: streams.video,
        audio: streams.audio,
        audio_candidates: &streams.audio_candidates,
        container: Some(&profile.container),
        video_codec: Some(&profile.video_codec),
        audio_codec: Some(&profile.audio_codec),
    };
    video_transcode::build_stream(info, options, &target)?;
    info.play_method = PlayMethod::Transcode;
    if let Some(subtitle) = streams.subtitle {
        let target = SubtitleTarget {
            play_method: PlayMethod::Transcode,
            container: Some(&profile.container),
            sub_protocol: Some(profile.protocol),
        };
        let chosen = subtitle_decision::subtitle_profile(
            source,
            subtitle,
            &options.profile.subtitle_profiles,
            target,
        );
        info.subtitle_delivery_method = chosen.method;
        info.subtitle_codecs = chosen.format.iter().cloned().collect();
        info.subtitle_format = chosen.format;
    }
    let video_limits = TranscodeReasons::VIDEO | TranscodeReasons::ContainerBitrateExceedsLimit;
    if info.transcode_reasons.intersects(video_limits) {
        transcoding_conditions::apply(info, &profile.conditions, ConditionScope::all(None));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use jf_core::ItemId;
    use jf_core::MediaStream;
    use jf_core::MediaStreamType;
    use jf_core::VideoType;

    use super::audio_candidates;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::EncodingContext;
    use crate::device_profile::ProfileType;
    use crate::device_profile::StreamProtocol;
    use crate::device_profile::SubtitleDeliveryMethod;
    use crate::device_profile::SubtitleProfile;
    use crate::device_profile::TranscodeSeekInfo;
    use crate::device_profile::TranscodingProfile;
    use crate::media_options::MediaOptions;
    use crate::media_source::AudioIndexSource;
    use crate::media_source::MediaSource;
    use crate::play_method::PlayMethod;
    use crate::stream_builder::StreamBuilder;
    use crate::stream_builder::TranscoderSupport;
    use crate::stream_info::StreamInfo;
    use crate::transcode_reasons::TranscodeReasons;

    struct Everything;

    impl TranscoderSupport for Everything {
        fn can_encode_to_audio_codec(&self, _codec: &str) -> bool {
            true
        }
    }

    fn direct(container: &str, video: &str, audio: &str) -> DirectPlayProfile {
        DirectPlayProfile {
            container: container.to_owned(),
            audio_codec: Some(audio.to_owned()),
            video_codec: Some(video.to_owned()),
            kind: ProfileType::Video,
        }
    }

    fn hls(container: &str, video: &str, audio: &str) -> TranscodingProfile {
        TranscodingProfile {
            container: container.to_owned(),
            kind: ProfileType::Video,
            video_codec: video.to_owned(),
            audio_codec: audio.to_owned(),
            protocol: StreamProtocol::Hls,
            estimate_content_length: false,
            enable_mpegts_m2ts_mode: false,
            transcode_seek_info: TranscodeSeekInfo::Auto,
            copy_timestamps: false,
            context: EncodingContext::Streaming,
            enable_subtitles_in_manifest: false,
            max_audio_channels: Some("2".to_owned()),
            min_segments: 1,
            segment_length: 0,
            break_on_non_key_frames: true,
            conditions: Vec::new(),
            enable_audio_vbr_encoding: true,
        }
    }

    fn stream(index: i32, kind: MediaStreamType, codec: &str) -> MediaStream {
        let mut stream = MediaStream::new(index, kind);
        stream.codec = Some(codec.to_owned());
        stream
    }

    /// An mp4 with h264 video and a 6-channel audio track in `audio`.
    fn source(audio: &str) -> MediaSource {
        let mut source = MediaSource::new("a".to_owned());
        source.container = Some("mov,mp4,m4a".to_owned());
        source.bitrate = Some(5_000_000);
        let mut video = stream(0, MediaStreamType::Video, "h264");
        video.profile = Some("High".to_owned());
        video.level = Some(41.0);
        video.bit_depth = Some(8);
        video.video.average_frame_rate = Some(23.976);
        let mut track = stream(1, MediaStreamType::Audio, audio);
        track.audio.channels = Some(6);
        track.bit_rate = Some(640_000);
        track.flags.is_default = true;
        source.streams = vec![video, track];
        source
    }

    fn options(source: MediaSource) -> MediaOptions {
        let profile = DeviceProfile {
            max_streaming_bitrate: Some(20_000_000),
            direct_play_profiles: vec![direct("mp4,m4v", "h264", "aac,mp3")],
            transcoding_profiles: vec![hls("ts", "h264", "aac,dts")],
            ..DeviceProfile::default()
        };
        let mut options = MediaOptions::new(profile);
        options.item_id = Some(ItemId::from_uuid(uuid::Uuid::from_u128(3)));
        options.media_sources = vec![source];
        options
    }

    fn decide(options: &MediaOptions) -> StreamInfo<'_> {
        StreamBuilder::new(&Everything)
            .optimal_video_stream(options)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn direct_play() {
        let options = options(source("aac"));
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::DirectPlay);
        assert_eq!(info.container.as_deref(), Some("mp4"));
        assert_eq!(info.source_container.as_deref(), Some("mp4"));
        assert_eq!(info.video_codecs, ["h264"]);
        assert_eq!(info.audio_codecs, ["aac"]);
        assert_eq!(info.audio_stream_index, Some(1));
        assert_eq!(info.transcode_reasons, TranscodeReasons::NONE);
        assert_eq!(info.source_transcoding, None);
    }

    #[test]
    fn direct_stream_for_another_audio_codec() {
        let mut options = options(source("dts"));
        options.profile.direct_play_profiles[0].container = "mkv".to_owned();
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::DirectStream);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::ContainerNotSupported | TranscodeReasons::AudioCodecNotSupported
        );
        assert_eq!(
            info.container.as_deref(),
            Some("mov,mp4,m4a"),
            "no profile names one of them"
        );
        assert_eq!(info.audio_codecs, ["aac", "mp3"]);
        assert_eq!(info.option(Some("h264"), "profile"), Some("high"));
        assert_eq!(info.option(Some("h264"), "level"), Some("41"));
        assert_eq!(info.max_framerate, Some(23.976));
        assert_eq!(info.audio_bitrate, Some(640_000), "the source's");
        assert_eq!(info.video_bitrate, Some(20_000_000 - 640_000));
        let transcoding = info.source_transcoding.expect("written");
        assert_eq!(transcoding.sub_protocol, StreamProtocol::Http);
    }

    #[test]
    fn transcode_for_another_video_codec() {
        let mut source = source("dts");
        source.streams[0].codec = Some("hevc".to_owned());
        let mut options = options(source);
        options.allow_audio_stream_copy = true;
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::VideoCodecNotSupported | TranscodeReasons::AudioCodecNotSupported
        );
        assert_eq!(info.container.as_deref(), Some("ts"));
        assert_eq!(info.sub_protocol, StreamProtocol::Hls);
        assert_eq!(info.video_codecs, ["h264"]);
        assert_eq!(info.audio_codecs, ["aac"], "HLS in MPEG-TS has no DTS");
        assert_eq!(info.transcoding_max_audio_channels, Some(2));
        assert_eq!(info.global_max_audio_channels, None);
        assert_eq!(info.min_segments, Some(1));
        assert!(info.break_on_non_key_frames);
        assert_eq!(
            info.option(Some("hevc"), "profile"),
            Some("high"),
            "the source's codec"
        );
        assert_eq!(
            info.capped_source_channels, None,
            "dts is not an output codec"
        );
        assert_eq!(info.audio_bitrate, Some(384_000), "down-mixed aac");
    }

    #[test]
    fn stereo_downmix_keeps_the_video() {
        let mut surround = options(source("aac"));
        crate::stereo_downmix::apply(&mut surround);
        let info = decide(&surround);
        assert_ne!(info.play_method, PlayMethod::DirectPlay, "six channels");
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::AudioChannelsNotSupported
        );
        assert_eq!(info.video_codecs, ["h264"]);
        assert!(
            !info.transcode_reasons.intersects(TranscodeReasons::VIDEO),
            "the video can be copied"
        );
        assert_eq!(info.global_max_audio_channels, Some(2));
        let mut stereo = source("aac");
        stereo.streams[1].audio.channels = Some(2);
        let mut two_channels = options(stereo);
        crate::stereo_downmix::apply(&mut two_channels);
        assert_eq!(
            decide(&two_channels).play_method,
            PlayMethod::DirectPlay,
            "already stereo"
        );
    }

    #[test]
    fn transcode_caps_the_channels() {
        let mut source = source("aac");
        source.streams[0].codec = Some("vc1".to_owned());
        let options = options(source);
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert!(
            info.transcode_reasons
                .intersects(TranscodeReasons::AudioChannelsNotSupported)
        );
        assert_eq!(info.capped_source_channels, Some(2));
        assert_eq!(info.global_max_audio_channels, Some(2));
        assert_eq!(
            info.audio_bitrate,
            Some(640_000),
            "read after the cap: not down-mixing"
        );
    }

    #[test]
    fn bitrate_limit() {
        let mut options = options(source("aac"));
        options.max_bitrate = Some(3_000_000);
        options.profile.transcoding_profiles[0].conditions =
            vec![crate::device_profile::ProfileCondition {
                condition: crate::device_profile::ConditionType::LessThanEqual,
                property: crate::device_profile::ConditionProperty::Width,
                value: "1280".to_owned(),
                is_required: false,
            }];
        options.profile.transcoding_profiles[0].max_audio_channels = Some("6".to_owned());
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert!(
            info.transcode_reasons
                .intersects(TranscodeReasons::ContainerBitrateExceedsLimit)
        );
        assert_eq!(info.max_width, Some(1280), "the profile's conditions apply");
        assert_eq!(info.audio_codecs, ["aac"]);
        assert_eq!(
            info.option(Some("h264"), "audiochannels"),
            None,
            "not copied over the limit"
        );
        assert_eq!(info.audio_stream_index, Some(1));
        assert_eq!(info.audio_bitrate, Some(448_000));
        assert_eq!(info.video_bitrate, Some(3_000_000 - 448_000));
    }

    #[test]
    fn discs_never_direct_play() {
        let mut source = source("aac");
        source.video_type = Some(VideoType::Dvd);
        let options = options(source);
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::DirectStream);
        assert_eq!(info.transcode_reasons, TranscodeReasons::NONE);
    }

    #[test]
    fn subtitles() {
        let mut source = source("aac");
        source
            .streams
            .push(stream(2, MediaStreamType::Subtitle, "srt"));
        let mut options = options(source);
        options.media_source_id = Some("A".to_owned());
        options.subtitle_stream_index = Some(2);
        let info = decide(&options);
        assert_eq!(
            info.play_method,
            PlayMethod::Transcode,
            "no way to deliver srt"
        );
        assert!(
            info.transcode_reasons
                .intersects(TranscodeReasons::SubtitleCodecNotSupported)
        );
        assert_eq!(
            info.subtitle_delivery_method,
            SubtitleDeliveryMethod::Encode
        );
        assert_eq!(info.subtitle_codecs, ["srt"]);
        options.profile.subtitle_profiles = vec![SubtitleProfile {
            format: Some("vtt".to_owned()),
            method: SubtitleDeliveryMethod::External,
            didl_mode: None,
            language: None,
            container: None,
        }];
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::DirectPlay);
        assert_eq!(
            info.subtitle_delivery_method,
            SubtitleDeliveryMethod::External
        );
        assert_eq!(info.subtitle_format.as_deref(), Some("vtt"));
    }

    #[test]
    fn candidate_tracks() {
        let mut source = source("aac");
        let mut second = stream(2, MediaStreamType::Audio, "ac3");
        second.language = Some("fre".to_owned());
        let mut third = stream(3, MediaStreamType::Audio, "mp3");
        third.flags.is_default = true;
        third.language = Some("fre".to_owned());
        source.streams.extend([second, third]);
        let options = options(source.clone());
        let indexes =
            |source: &MediaSource, audio: Option<usize>, options: &MediaOptions| -> Vec<i32> {
                let audio = audio.map(|at| &source.streams[at]);
                audio_candidates(source, audio, options)
                    .iter()
                    .map(|stream| stream.index)
                    .collect()
            };
        assert_eq!(
            indexes(&source, Some(1), &options),
            [1, 3],
            "default tracks"
        );
        assert_eq!(indexes(&source, Some(2), &options), [1, 2, 3], "any track");
        assert!(indexes(&source, None, &options).is_empty());
        source.default_audio_index_source = AudioIndexSource {
            language: true,
            ..AudioIndexSource::default()
        };
        assert_eq!(
            indexes(&source, Some(2), &options),
            [2, 3],
            "the same language"
        );
        source.default_audio_index_source.default = true;
        assert_eq!(indexes(&source, Some(2), &options), [3]);
        assert_eq!(
            indexes(&source, Some(1), &options),
            [1],
            "the same (unknown) language"
        );
        source.default_audio_index_source = AudioIndexSource {
            default: true,
            ..AudioIndexSource::default()
        };
        assert_eq!(indexes(&source, Some(2), &options), [1, 3]);
        source.default_audio_index_source.user = true;
        assert_eq!(indexes(&source, Some(2), &options), [2], "the user's pick");
        source.default_audio_index_source.user = false;
        for stream in &mut source.streams {
            stream.flags.is_default = false;
        }
        assert_eq!(
            indexes(&source, Some(2), &options),
            [2],
            "no default track: the selected one (Jellyfin: none)"
        );
    }

    #[test]
    fn requested_tracks() {
        let mut source = source("aac");
        source
            .streams
            .push(stream(2, MediaStreamType::Audio, "ac3"));
        let options = options(source.clone());
        let indexes = |source: &MediaSource, options: &MediaOptions| -> Vec<i32> {
            let audio = Some(&source.streams[2]);
            audio_candidates(source, audio, options)
                .iter()
                .map(|stream| stream.index)
                .collect()
        };
        let mut picked = options;
        picked.audio_stream_index = Some(2);
        assert_eq!(indexes(&source, &picked), [2], "the request's pick");
        picked.audio_stream_index = Some(0);
        assert_eq!(indexes(&source, &picked), [2], "index 0 is a pick too");
        picked.audio_stream_index = Some(-1);
        assert_eq!(indexes(&source, &picked), [1, 2]);
    }

    fn width_limit() -> crate::device_profile::ProfileCondition {
        crate::device_profile::ProfileCondition {
            condition: crate::device_profile::ConditionType::LessThanEqual,
            property: crate::device_profile::ConditionProperty::Width,
            value: "1280".to_owned(),
            is_required: false,
        }
    }

    #[test]
    fn transcoding_conditions_need_a_video_reason() {
        let mut options = options(source("dts"));
        options.enable_direct_play = false;
        options.enable_direct_stream = false;
        options.profile.transcoding_profiles[0].conditions = vec![width_limit()];
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(info.max_width, None, "no video or bitrate reason");
        assert_eq!(info.transcode_reasons, TranscodeReasons::NONE);
    }

    #[test]
    fn source_switches() {
        let mut options = options(source("aac"));
        options.media_sources[0].supports_direct_play = false;
        assert_eq!(decide(&options).play_method, PlayMethod::DirectStream);
        options.media_sources[0].supports_direct_stream = false;
        let info = decide(&options);
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::DirectPlayError | TranscodeReasons::AudioChannelsNotSupported,
            "nothing failed but the source's switches"
        );
    }

    #[test]
    fn transcoding_profile_choice() {
        let mut source = source("aac");
        source.streams[0].codec = Some("vc1".to_owned());
        let mut options = options(source);
        options.profile.transcoding_profiles =
            vec![hls("mp4", "h264", "aac"), hls("ts", "vc1", "aac")];
        options.allow_video_stream_copy = true;
        assert_eq!(
            decide(&options).container.as_deref(),
            Some("ts"),
            "copies the video"
        );
        options.allow_video_stream_copy = false;
        assert_eq!(
            decide(&options).container.as_deref(),
            Some("mp4"),
            "copying not allowed"
        );
        options.allow_video_stream_copy = true;
        options.media_sources[0].use_most_compatible_transcoding_profile = true;
        options.profile.transcoding_profiles =
            vec![hls("ts", "h264", "aac"), hls("mp4", "vc1", "aac")];
        assert_eq!(
            decide(&options).container.as_deref(),
            Some("ts"),
            "MPEG-TS only"
        );
        options.media_sources[0].use_most_compatible_transcoding_profile = false;
        options.profile.codec_profiles = vec![crate::device_profile::CodecProfile {
            kind: crate::device_profile::CodecType::Video,
            conditions: vec![width_limit()],
            apply_conditions: Vec::new(),
            codec: Some("vc1".to_owned()),
            container: None,
            sub_container: None,
        }];
        options.media_sources[0].streams[0].video.width = Some(1920);
        options.profile.transcoding_profiles =
            vec![hls("mkv", "h264", "aac"), hls("mp4", "vc1", "aac")];
        assert_eq!(
            decide(&options).container.as_deref(),
            Some("mp4"),
            "the codec at least matches"
        );
    }

    #[test]
    fn hls_codecs_and_bitrate_floor() {
        let mut source = source("aac");
        source.streams[0].codec = Some("vc1".to_owned());
        let mut options = options(source);
        options.profile.transcoding_profiles = vec![hls("ts", "mpeg4,h264", "aac")];
        options.max_bitrate = Some(100_000);
        let info = decide(&options);
        assert_eq!(info.video_codecs, ["h264"], "HLS carries no MPEG-4 part 2");
        assert_eq!(info.audio_bitrate, Some(128_000));
        assert_eq!(info.video_bitrate, Some(64_000), "never below 64 kbit/s");
    }

    #[test]
    fn low_bitrate_mono() {
        let mut source = source("aac");
        source.streams[0].codec = Some("vc1".to_owned());
        source.streams[1].audio.channels = Some(1);
        source.streams[1].bit_rate = Some(32_000);
        let mut options = options(source);
        options.profile.transcoding_profiles = vec![hls("ts", "h264", "mp3")];
        let info = decide(&options);
        assert_eq!(info.audio_codecs, ["mp3"]);
        assert_eq!(
            info.audio_bitrate,
            Some(64_000),
            "mp3's 128 kbit/s capped for mono"
        );
    }
}
