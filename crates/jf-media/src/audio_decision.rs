//! The decision for an audio item (`StreamBuilder.GetOptimalAudioStream`
//! for one source), and the audio codec checks video decisions share.

use jf_core::MediaStream;
use jf_core::dotnet_text;

use crate::condition_processor;
use crate::condition_processor::AudioFacts;
use crate::condition_processor::ConditionError;
use crate::container_helper;
use crate::device_profile::CodecProfile;
use crate::device_profile::CodecType;
use crate::device_profile::DirectPlayProfile;
use crate::device_profile::EncodingContext;
use crate::device_profile::ProfileCondition;
use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::media_options::MediaOptions;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::profile_matching;
use crate::profile_matching::ProfileBitrates;
use crate::stream_builder;
use crate::stream_builder::DecisionError;
use crate::stream_builder::TranscoderSupport;
use crate::stream_info::SourceTranscoding;
use crate::stream_info::StreamInfo;
use crate::transcode_reasons::TranscodeReasons;
use crate::transcoding_conditions;
use crate::transcoding_conditions::ConditionScope;

/// The decision for `source`; `None` when it must be transcoded and
/// cannot be.
pub(crate) fn audio_item<'s>(
    transcoder: &dyn TranscoderSupport,
    source: &'s MediaSource,
    options: &MediaOptions,
) -> Result<Option<StreamInfo<'s>>, DecisionError> {
    let mut info = StreamInfo::new(source, ProfileType::Audio);
    info.item_id = options.item_id;
    info.context = options.context;
    let container = source.container.as_deref();
    if options.force_direct_play || options.force_direct_stream {
        info.play_method = if options.force_direct_play {
            PlayMethod::DirectPlay
        } else {
            PlayMethod::DirectStream
        };
        info.container = single_audio_container(container, options, None);
        return Ok(Some(info));
    }
    let audio = source
        .default_audio_stream(None)
        .ok_or(DecisionError::NoAudioStream)?;
    let direct = direct_play_profile(source, audio, options);
    let mut reasons = direct.reasons;
    if direct.method == Some(PlayMethod::DirectPlay) {
        let failures = audio_codec_failures(options, container, audio)?;
        reasons |= failures;
        if failures.is_empty() {
            info.play_method = PlayMethod::DirectPlay;
            info.container = single_audio_container(container, options, direct.profile);
            return Ok(Some(info));
        }
    }
    if direct.method == Some(PlayMethod::DirectStream) {
        // The profile's container when it is mp4 (or ts, the default).
        // Jellyfin checks the codec against HLS's lists here only when the
        // source already carries an HLS sub protocol, which a source
        // fresh from the library never does.
        let remux = direct
            .profile
            .map(|profile| profile.container.as_str())
            .filter(|container| container.eq_ignore_ascii_case("mp4"))
            .unwrap_or("ts");
        info.play_method = PlayMethod::DirectStream;
        info.container = Some(remux.to_owned());
        info.transcode_reasons = reasons;
        info.sub_protocol = StreamProtocol::Http;
        info.source_transcoding = Some(SourceTranscoding {
            container: Some(remux.to_owned()),
            sub_protocol: StreamProtocol::Http,
        });
        return Ok(Some(info));
    }
    if !transcode(transcoder, &mut info, audio, options)? {
        return Ok(None);
    }
    info.transcode_reasons = reasons;
    Ok(Some(info))
}

/// Sets up transcoding with the first audio transcoding profile whose
/// codec the transcoder can produce; `false` when the source cannot be
/// transcoded.
fn transcode(
    transcoder: &dyn TranscoderSupport,
    info: &mut StreamInfo<'_>,
    audio: &MediaStream,
    options: &MediaOptions,
) -> Result<bool, DecisionError> {
    let profile = &options.profile;
    let transcoding = profile.transcoding_profiles.iter().find(|candidate| {
        let codec = if candidate.audio_codec.is_empty() {
            &candidate.container
        } else {
            &candidate.audio_codec
        };
        candidate.kind == ProfileType::Audio
            && candidate.context == options.context
            && transcoder.can_encode_to_audio_codec(codec)
    });
    if let Some(transcoding) = transcoding {
        if !info.media_source.supports_transcoding {
            return Ok(false);
        }
        stream_builder::apply_transcoding_profile(info, transcoding);
        let facts = audio_facts(audio);
        let conditions = audio_conditions(
            &profile.codec_profiles,
            Some(&transcoding.container),
            Some(&transcoding.audio_codec),
            &facts,
            false,
        )?;
        transcoding_conditions::apply(info, conditions, ConditionScope::all(None));
        info.global_max_audio_channels = options.max_audio_channels;
        set_audio_bitrate(info, options);
        // Jellyfin also checks that no codec is set yet; nothing sets one
        // on this path.
        if !dotnet_text::is_blank(&transcoding.audio_codec) {
            info.audio_codecs = vec![transcoding.audio_codec.clone()];
        }
    }
    Ok(true)
}

/// The transcoded audio bitrate: the requested one, else the profile's
/// for streamed music, else the limit, never above the limit or a
/// condition's cap.
fn set_audio_bitrate(info: &mut StreamInfo<'_>, options: &MediaOptions) {
    let limit = options.max_bitrate(true);
    let music = ProfileBitrates::of(&options.profile).music_streaming_transcoding;
    let requested = options.audio_transcoding_bitrate.unwrap_or(
        if options.context == EncodingContext::Streaming {
            music
        } else {
            limit
        },
    );
    let bitrate = requested.min(limit);
    info.audio_bitrate = Some(
        info.audio_bitrate
            .map_or(bitrate, |capped| capped.min(bitrate)),
    );
}

/// `NormalizeMediaSourceFormatIntoSingleContainer` for audio.
fn single_audio_container(
    container: Option<&str>,
    options: &MediaOptions,
    play_profile: Option<&DirectPlayProfile>,
) -> Option<String> {
    stream_builder::single_container(
        container,
        &options.profile,
        ProfileType::Audio,
        play_profile,
    )
}

/// `GetAudioDirectPlayProfile`'s result.
struct DirectAudio<'p> {
    profile: Option<&'p DirectPlayProfile>,
    method: Option<PlayMethod>,
    reasons: TranscodeReasons,
}

/// `GetAudioDirectPlayProfile`: a profile that plays the file, or one
/// that takes its codec in another container (direct stream).
fn direct_play_profile<'p>(
    source: &MediaSource,
    audio: &MediaStream,
    options: &'p MediaOptions,
) -> DirectAudio<'p> {
    let profiles = &options.profile.direct_play_profiles;
    let audio_profiles = || {
        profiles
            .iter()
            .filter(|profile| profile.kind == ProfileType::Audio)
    };
    let mut reasons = TranscodeReasons::NONE;
    let profile = match audio_profiles().find(|profile| plays_directly(profile, source, audio)) {
        Some(profile) => profile,
        None => match audio_profiles().find(|profile| streams_directly(profile, source, audio)) {
            Some(profile) => {
                reasons |= TranscodeReasons::ContainerNotSupported;
                profile
            }
            None => {
                return DirectAudio {
                    profile: None,
                    method: None,
                    reasons: stream_builder::direct_play_failures(
                        source,
                        None,
                        Some(audio),
                        profiles,
                    ),
                };
            }
        },
    };
    let over_limit = stream_builder::is_bitrate_limit_exceeded(source, options.max_bitrate(true));
    let mut method = None;
    if source.supports_direct_play && reasons.is_empty() {
        if over_limit {
            reasons |= TranscodeReasons::ContainerBitrateExceedsLimit;
        } else if options.enable_direct_play {
            return DirectAudio {
                profile: Some(profile),
                method: Some(PlayMethod::DirectPlay),
                reasons,
            };
        }
    }
    if source.supports_direct_stream {
        if over_limit {
            reasons |= TranscodeReasons::ContainerBitrateExceedsLimit;
        } else if reasons == TranscodeReasons::ContainerNotSupported {
            method = Some(PlayMethod::DirectStream);
        }
    }
    DirectAudio {
        profile: Some(profile),
        method,
        reasons,
    }
}

/// `IsAudioContainerSupported`: the container is listed, and Matroska
/// only when listed itself (a profile listing WebM also matches `mkv`).
fn container_supported(profile: &DirectPlayProfile, source: &MediaSource) -> bool {
    let container = source.container.as_deref();
    profile_matching::supports_container(profile, container)
        && (!container_helper::contains_container(Some("mkv"), container)
            || profile_matching::supports_container(profile, Some("mkv")))
}

/// `IsAudioDirectPlaySupported`.
fn plays_directly(profile: &DirectPlayProfile, source: &MediaSource, audio: &MediaStream) -> bool {
    container_supported(profile, source)
        && profile_matching::supports_audio_codec(profile, audio.codec.as_deref())
}

/// `IsAudioDirectStreamSupported`: the container is not supported but the
/// profile names the codec (as its codec or its container).
fn streams_directly(
    profile: &DirectPlayProfile,
    source: &MediaSource,
    audio: &MediaStream,
) -> bool {
    if container_supported(profile, source) {
        return false;
    }
    let codec = audio.codec.as_deref();
    let same = |name: Option<&str>| match (name, codec) {
        (Some(name), Some(codec)) => name.eq_ignore_ascii_case(codec),
        (None, None) => true,
        _ => false,
    };
    same(profile.audio_codec.as_deref()) || same(Some(&profile.container))
}

/// What audio conditions are checked against (an audio file's stream:
/// no profile or secondary track).
pub(crate) fn audio_facts(audio: &MediaStream) -> AudioFacts {
    AudioFacts {
        channels: audio.audio.channels,
        bitrate: audio.bit_rate,
        sample_rate: audio.audio.sample_rate,
        bit_depth: audio.bit_depth,
        profile: None,
        is_secondary: None,
    }
}

/// `GetProfileConditionsForAudio`: the conditions of audio codec profiles
/// that apply to `codec` in `container`; with `failed_only`, only those
/// the stream fails.
pub(crate) fn audio_conditions<'p>(
    codec_profiles: &'p [CodecProfile],
    container: Option<&str>,
    codec: Option<&str>,
    facts: &AudioFacts,
    failed_only: bool,
) -> Result<Vec<&'p ProfileCondition>, ConditionError> {
    let check =
        |condition: &ProfileCondition| condition_processor::audio_condition(condition, facts);
    codec_conditions(
        codec_profiles,
        CodecType::Audio,
        container,
        codec,
        check,
        failed_only,
    )
}

/// The conditions of `kind` codec profiles for `codec` in `container`
/// whose apply conditions hold (checked in order, stopping at the first
/// that does not).
pub(crate) fn codec_conditions<'p>(
    codec_profiles: &'p [CodecProfile],
    kind: CodecType,
    container: Option<&str>,
    codec: Option<&str>,
    check: impl Fn(&ProfileCondition) -> Result<bool, ConditionError>,
    failed_only: bool,
) -> Result<Vec<&'p ProfileCondition>, ConditionError> {
    let mut conditions = Vec::new();
    for profile in codec_profiles {
        let applies = profile.kind == kind
            && profile_matching::codec_profile_applies(
                profile,
                codec.unwrap_or_default(),
                container,
                false,
            );
        if !applies || !all_hold(&profile.apply_conditions, &check)? {
            continue;
        }
        for condition in &profile.conditions {
            if !failed_only || !check(condition)? {
                conditions.push(condition);
            }
        }
    }
    Ok(conditions)
}

/// Whether every condition holds, stopping at the first that does not.
pub(crate) fn all_hold(
    conditions: &[ProfileCondition],
    check: impl Fn(&ProfileCondition) -> Result<bool, ConditionError>,
) -> Result<bool, ConditionError> {
    for condition in conditions {
        if !check(condition)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `GetCompatibilityAudioCodec` for an audio file: why its stream cannot
/// be played as it is in `container`.
fn audio_codec_failures(
    options: &MediaOptions,
    container: Option<&str>,
    audio: &MediaStream,
) -> Result<TranscodeReasons, ConditionError> {
    let facts = audio_facts(audio);
    let codec = audio.codec.as_deref();
    let failed = audio_conditions(
        &options.profile.codec_profiles,
        container,
        codec,
        &facts,
        true,
    )?;
    Ok(stream_builder::failure_reasons(failed))
}

#[cfg(test)]
mod tests {
    use jf_core::ItemId;
    use jf_core::MediaStream;
    use jf_core::MediaStreamType;

    use crate::device_profile::CodecProfile;
    use crate::device_profile::CodecType;
    use crate::device_profile::ConditionProperty;
    use crate::device_profile::ConditionType;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::EncodingContext;
    use crate::device_profile::ProfileCondition;
    use crate::device_profile::ProfileType;
    use crate::device_profile::StreamProtocol;
    use crate::device_profile::TranscodeSeekInfo;
    use crate::device_profile::TranscodingProfile;
    use crate::media_options::MediaOptions;
    use crate::media_source::MediaSource;
    use crate::play_method::PlayMethod;
    use crate::stream_builder::DecisionError;
    use crate::stream_builder::StreamBuilder;
    use crate::stream_builder::TranscoderSupport;
    use crate::stream_info::SourceTranscoding;
    use crate::transcode_reasons::TranscodeReasons;

    /// Encodes everything but `cannot`.
    struct Encoders {
        cannot: &'static str,
    }

    impl TranscoderSupport for Encoders {
        fn can_encode_to_audio_codec(&self, codec: &str) -> bool {
            codec != self.cannot
        }
    }

    const ALL: Encoders = Encoders { cannot: "" };

    fn direct(container: &str, audio_codec: Option<&str>) -> DirectPlayProfile {
        DirectPlayProfile {
            container: container.to_owned(),
            audio_codec: audio_codec.map(str::to_owned),
            video_codec: None,
            kind: ProfileType::Audio,
        }
    }

    fn mp3_transcoding() -> TranscodingProfile {
        TranscodingProfile {
            container: "mp3".to_owned(),
            kind: ProfileType::Audio,
            video_codec: String::new(),
            audio_codec: "mp3".to_owned(),
            protocol: StreamProtocol::Http,
            estimate_content_length: true,
            enable_mpegts_m2ts_mode: false,
            transcode_seek_info: TranscodeSeekInfo::Bytes,
            copy_timestamps: false,
            context: EncodingContext::Streaming,
            enable_subtitles_in_manifest: false,
            max_audio_channels: Some("2".to_owned()),
            min_segments: 0,
            segment_length: 3,
            break_on_non_key_frames: false,
            conditions: Vec::new(),
            enable_audio_vbr_encoding: true,
        }
    }

    fn condition(property: ConditionProperty, value: &str) -> ProfileCondition {
        ProfileCondition {
            condition: ConditionType::LessThanEqual,
            property,
            value: value.to_owned(),
            is_required: false,
        }
    }

    fn audio_profile(codec: &str, conditions: Vec<ProfileCondition>) -> CodecProfile {
        CodecProfile {
            kind: CodecType::Audio,
            conditions,
            apply_conditions: Vec::new(),
            codec: Some(codec.to_owned()),
            container: None,
            sub_container: None,
        }
    }

    fn source(id: &str, container: &str, codec: &str) -> MediaSource {
        let mut source = MediaSource::new(id.to_owned());
        source.container = Some(container.to_owned());
        source.bitrate = Some(900_000);
        let mut audio = MediaStream::new(0, MediaStreamType::Audio);
        audio.codec = Some(codec.to_owned());
        audio.audio.channels = Some(6);
        source.streams = vec![audio];
        source
    }

    fn options(direct_play: Vec<DirectPlayProfile>, sources: Vec<MediaSource>) -> MediaOptions {
        let profile = DeviceProfile {
            id: Some("0f".to_owned()),
            direct_play_profiles: direct_play,
            transcoding_profiles: vec![mp3_transcoding()],
            ..DeviceProfile::default()
        };
        let mut options = MediaOptions::new(profile);
        options.item_id = Some(ItemId::from_uuid(uuid::Uuid::from_u128(7)));
        options.device_id = Some("device".to_owned());
        options.media_sources = sources;
        options
    }

    #[test]
    fn direct_play() {
        let options = options(
            vec![direct("m4a", None)],
            vec![source("a", "mov,mp4,m4a", "aac")],
        );
        let builder = StreamBuilder::new(&ALL);
        let info = builder.optimal_audio_stream(&options).unwrap().unwrap();
        assert_eq!(info.play_method, PlayMethod::DirectPlay);
        assert_eq!(
            info.container.as_deref(),
            Some("m4a"),
            "one container of the list"
        );
        assert_eq!(info.transcode_reasons, TranscodeReasons::NONE);
        assert_eq!(info.device_id.as_deref(), Some("device"));
        assert_eq!(info.device_profile_id.as_deref(), Some("0f"));
        assert_eq!(info.item_id, options.item_id);
        assert_eq!(info.source_transcoding, None);
    }

    #[test]
    fn matroska_needs_its_own_entry() {
        let options = options(
            vec![direct("webm", None)],
            vec![source("a", "mkv,webm", "opus")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::NONE,
            "Jellyfin's reasons miss the Matroska rule"
        );
        let options = self::options(
            vec![direct("flac", None)],
            vec![source("a", "wav", "pcm_s16le")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::ContainerNotSupported | TranscodeReasons::AudioCodecNotSupported,
            "no video reason for an audio file"
        );
        let webm_mp3 = direct("webm", Some("mp3"));
        let options = self::options(
            vec![direct("webm", None), webm_mp3],
            vec![source("a", "mkv,webm", "opus")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::NONE,
            "the first full match counts"
        );
        let options = self::options(
            vec![direct("webm,mkv", None)],
            vec![source("a", "mkv,webm", "opus")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::DirectPlay, "listed itself");
    }

    #[test]
    fn direct_stream_into_the_profile_container() {
        let options = options(
            vec![direct("mp4", Some("aac"))],
            vec![source("a", "adts", "AAC")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::DirectStream);
        assert_eq!(info.container.as_deref(), Some("mp4"));
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::ContainerNotSupported
        );
        let remux = SourceTranscoding {
            container: Some("mp4".to_owned()),
            sub_protocol: StreamProtocol::Http,
        };
        assert_eq!(info.source_transcoding, Some(remux));
        let options = self::options(
            vec![direct("flac", Some("aac"))],
            vec![source("a", "adts", "aac")],
        );
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.container.as_deref(),
            Some("ts"),
            "other containers stream as ts"
        );
    }

    #[test]
    fn source_switches() {
        let mut options = options(
            vec![direct("flac", None)],
            vec![source("a", "flac", "flac")],
        );
        options.media_sources[0].supports_direct_play = false;
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(info.transcode_reasons, TranscodeReasons::NONE);
        let mut options = self::options(
            vec![direct("mp4", Some("aac"))],
            vec![source("a", "adts", "aac")],
        );
        options.media_sources[0].supports_direct_stream = false;
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::ContainerNotSupported
        );
        let mut options =
            self::options(vec![direct("mp4", None)], vec![source("a", "adts", "aac")]);
        options.media_sources[0].streams[0].codec = None;
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.play_method,
            PlayMethod::DirectStream,
            "no codec on either side"
        );
    }

    #[test]
    fn bitrate_limit_transcodes() {
        let mut options = options(
            vec![direct("flac", None)],
            vec![source("a", "flac", "flac")],
        );
        options.profile.max_streaming_bitrate = Some(100_000);
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::ContainerBitrateExceedsLimit
        );
        assert_eq!(info.container.as_deref(), Some("mp3"));
        assert_eq!(info.audio_codecs, ["mp3"]);
        assert_eq!(info.audio_bitrate, Some(100_000), "capped by the limit");
        assert_eq!(info.transcoding_max_audio_channels, Some(2));
        assert_eq!(info.transcode_seek_info, TranscodeSeekInfo::Bytes);
        assert_eq!(info.segment_length, Some(3));
        assert_eq!(info.min_segments, None);
        assert!(info.estimate_content_length && info.enable_audio_vbr_encoding);
        options.profile.max_streaming_bitrate = None;
        options.profile.transcoding_profiles[0].segment_length = 0;
        options.max_audio_channels = Some(1);
        options.enable_direct_play = false;
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::NONE,
            "direct play turned off"
        );
        assert_eq!(info.audio_bitrate, Some(128_000), "the music default");
        assert_eq!(info.global_max_audio_channels, Some(1));
        assert_eq!(info.segment_length, None);
    }

    #[test]
    fn codec_conditions() {
        let mut options = options(
            vec![direct("flac", None)],
            vec![source("a", "flac", "flac")],
        );
        options.profile.codec_profiles = vec![
            audio_profile(
                "flac",
                vec![condition(ConditionProperty::AudioChannels, "2")],
            ),
            audio_profile(
                "mp3",
                vec![condition(ConditionProperty::AudioBitrate, "96000")],
            ),
        ];
        options.audio_transcoding_bitrate = Some(320_000);
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::Transcode);
        assert_eq!(
            info.transcode_reasons,
            TranscodeReasons::AudioChannelsNotSupported
        );
        assert_eq!(info.audio_bitrate, Some(96_000), "the mp3 profile's cap");
        let mut stereo_only = condition(ConditionProperty::AudioChannels, "2");
        stereo_only.condition = ConditionType::Equals;
        options.profile.codec_profiles[0].apply_conditions = vec![stereo_only];
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(
            info.play_method,
            PlayMethod::DirectPlay,
            "the profile does not apply"
        );
        options.profile.codec_profiles[0].apply_conditions.clear();
        options.profile.codec_profiles[0].conditions[0].property = ConditionProperty::VideoBitrate;
        let error = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap_err();
        assert!(
            matches!(error, DecisionError::Condition(_)),
            "Jellyfin throws"
        );
    }

    #[test]
    fn transcoding_availability() {
        let mut options = options(Vec::new(), vec![source("a", "flac", "flac")]);
        let builder = StreamBuilder::new(&Encoders { cannot: "mp3" });
        let info = builder.optimal_audio_stream(&options).unwrap().unwrap();
        assert_eq!(
            info.play_method,
            PlayMethod::Transcode,
            "returned without a profile"
        );
        assert_eq!(info.container, None);
        options.media_sources[0].supports_transcoding = false;
        assert!(builder.optimal_audio_stream(&options).unwrap().is_some());
        let none = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap();
        assert!(none.is_none(), "needs transcoding it cannot have");
        options.profile.transcoding_profiles[0].audio_codec = String::new();
        let builder = StreamBuilder::new(&Encoders { cannot: "mp3" });
        assert!(
            builder.optimal_audio_stream(&options).unwrap().is_some(),
            "the container names the codec"
        );
    }

    #[test]
    fn forced_methods_and_sources() {
        let mut options = options(
            Vec::new(),
            vec![source("a", "flac", "flac"), source("B", "ogg,oga", "opus")],
        );
        options.force_direct_stream = true;
        options.media_source_id = Some("b".to_owned());
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::DirectStream);
        assert_eq!(info.media_source.id, "B");
        assert_eq!(
            info.container.as_deref(),
            Some("ogg,oga"),
            "no profile picks one"
        );
        options.force_direct_play = true;
        options.media_source_id = None;
        let info = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap()
            .unwrap();
        assert_eq!(info.play_method, PlayMethod::DirectPlay);
        assert_eq!(info.media_source.id, "a");
        options.force_direct_play = false;
        options.force_direct_stream = false;
        options.media_sources[0].streams.clear();
        let error = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap_err();
        assert_eq!(error, DecisionError::NoAudioStream);
        options.item_id = None;
        options.device_id = None;
        let error = StreamBuilder::new(&ALL)
            .optimal_audio_stream(&options)
            .unwrap_err();
        assert_eq!(error, DecisionError::MissingDeviceId);
    }
}
