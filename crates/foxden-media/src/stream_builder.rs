//! `StreamBuilder`: picks how each media source reaches a device (direct
//! play, direct stream or transcode) and the best source, from the
//! device's profile. The decisions themselves are in
//! the audio, video and subtitle decision modules.

use foxden_core::MediaStream;
use foxden_core::dotnet_text;
use thiserror::Error;

use crate::audio_decision;
use crate::condition_processor::ConditionError;
use crate::container_helper;
use crate::device_profile::ConditionProperty;
use crate::device_profile::DeviceProfile;
use crate::device_profile::DirectPlayProfile;
use crate::device_profile::ProfileCondition;
use crate::device_profile::ProfileType;
use crate::device_profile::TranscodingProfile;
use crate::media_options::MediaOptions;
use crate::media_source::MediaProtocol;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::profile_matching;
use crate::stream_info::SourceTranscoding;
use crate::stream_info::StreamInfo;
use crate::transcode_reasons::TranscodeReasons;
use crate::video_decision;

/// What the transcoder can produce (`ITranscoderSupport`; Jellyfin's
/// subtitle checks always answer yes, so only audio is asked).
pub trait TranscoderSupport {
    /// Whether audio can be encoded to `codec`.
    fn can_encode_to_audio_codec(&self, codec: &str) -> bool;
}

/// A request Jellyfin rejects (it throws).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecisionError {
    #[error(transparent)]
    Condition(#[from] ConditionError),
    #[error("a device id is required without an item id")]
    MissingDeviceId,
    #[error("MediaSourceId is required when a specific {0} stream is requested")]
    MissingMediaSourceId(&'static str),
    #[error("the media source has no audio stream")]
    NoAudioStream,
}

/// Makes playback decisions with what the transcoder supports.
pub struct StreamBuilder<'a> {
    transcoder: &'a dyn TranscoderSupport,
}

impl<'a> StreamBuilder<'a> {
    #[must_use]
    pub fn new(transcoder: &'a dyn TranscoderSupport) -> Self {
        Self { transcoder }
    }

    /// `GetOptimalAudioStream`: the decision for the best audio source
    /// (`None` when no source can play).
    ///
    /// # Errors
    /// The request lacks a device id, a source has no audio stream, or a
    /// profile condition cannot be evaluated.
    pub fn optimal_audio_stream<'s>(
        &self,
        options: &'s MediaOptions,
    ) -> Result<Option<StreamInfo<'s>>, DecisionError> {
        validate(options, false)?;
        let mut streams = Vec::new();
        for source in &options.media_sources {
            if !is_wanted(options, source) {
                continue;
            }
            if let Some(mut info) = audio_decision::audio_item(self.transcoder, source, options)? {
                info.device_id.clone_from(&options.device_id);
                info.device_profile_id.clone_from(&options.profile.id);
                streams.push(info);
            }
        }
        Ok(optimal_stream(streams, options.max_bitrate(true)))
    }

    /// `GetOptimalVideoStream`: the decision for the best video source.
    ///
    /// # Errors
    /// The request lacks a device id, picks streams without a source id,
    /// or a profile condition cannot be evaluated.
    pub fn optimal_video_stream<'s>(
        &self,
        options: &'s MediaOptions,
    ) -> Result<Option<StreamInfo<'s>>, DecisionError> {
        validate(options, true)?;
        let mut streams = Vec::new();
        for source in &options.media_sources {
            if is_wanted(options, source) {
                let mut info = video_decision::video_item(source, options)?;
                info.device_id.clone_from(&options.device_id);
                info.device_profile_id.clone_from(&options.profile.id);
                streams.push(info);
            }
        }
        Ok(optimal_stream(streams, options.max_bitrate(false)))
    }
}

/// Whether `source` is the one asked for (any, without a source id).
fn is_wanted(options: &MediaOptions, source: &MediaSource) -> bool {
    options
        .wanted_source_id()
        .is_none_or(|wanted| source.id.eq_ignore_ascii_case(wanted))
}

/// `ValidateMediaOptions`.
fn validate(options: &MediaOptions, is_video: bool) -> Result<(), DecisionError> {
    let has_device = options
        .device_id
        .as_deref()
        .is_some_and(|device| !device.is_empty());
    if options.item_id.is_none() && !has_device {
        return Err(DecisionError::MissingDeviceId);
    }
    if is_video && options.wanted_source_id().is_none() {
        if options.audio_stream_index.is_some() {
            return Err(DecisionError::MissingMediaSourceId("audio"));
        }
        if options.subtitle_stream_index.is_some() {
            return Err(DecisionError::MissingMediaSourceId("subtitle"));
        }
    }
    Ok(())
}

/// `GetOptimalStream`: direct play of a local file first, then any direct
/// method, local files, and the bitrate nearest the limit; ties keep the
/// sources' order.
pub(crate) fn optimal_stream(
    streams: Vec<StreamInfo<'_>>,
    max_bitrate: i32,
) -> Option<StreamInfo<'_>> {
    streams.into_iter().min_by_key(|info| {
        let is_file = info.media_source.protocol == MediaProtocol::File;
        let direct_file = info.play_method == PlayMethod::DirectPlay && is_file;
        let direct = matches!(
            info.play_method,
            PlayMethod::DirectPlay | PlayMethod::DirectStream
        );
        let distance = match info.media_source.bitrate {
            Some(bitrate) if max_bitrate > 0 => (i64::from(bitrate) - i64::from(max_bitrate)).abs(),
            _ => 0,
        };
        (!direct_file, !direct, !is_file, distance)
    })
}

/// `NormalizeMediaSourceFormatIntoSingleContainer`: the first container
/// of a list ("mov,mp4,m4a") that a direct play profile of `kind` (or
/// `play_profile`) supports; other input unchanged.
pub(crate) fn single_container(
    input: Option<&str>,
    profile: &DeviceProfile,
    kind: ProfileType,
    play_profile: Option<&DirectPlayProfile>,
) -> Option<String> {
    let Some(list) = input.filter(|input| input.contains(',')) else {
        return input.map(str::to_owned);
    };
    let play_profiles = play_profile.map_or(
        profile.direct_play_profiles.as_slice(),
        std::slice::from_ref,
    );
    let supported = container_helper::split(Some(list))
        .into_iter()
        .find(|format| {
            play_profiles.iter().any(|play_profile| {
                play_profile.kind == kind
                    && profile_matching::supports_container(play_profile, Some(format))
            })
        });
    Some(supported.unwrap_or(list).to_owned())
}

/// `SetStreamInfoOptionsFromTranscodingProfile`.
pub(crate) fn apply_transcoding_profile(info: &mut StreamInfo<'_>, profile: &TranscodingProfile) {
    info.source_transcoding = Some(SourceTranscoding {
        container: Some(profile.container.clone()),
        sub_protocol: profile.protocol,
    });
    // Jellyfin sets these only for a transcode, the only decision that
    // gets here.
    info.container = Some(profile.container.clone());
    info.sub_protocol = profile.protocol;
    info.transcode_seek_info = profile.transcode_seek_info;
    if let Some(channels) = profile
        .max_audio_channels
        .as_deref()
        .and_then(dotnet_text::parse_int)
    {
        info.transcoding_max_audio_channels = Some(channels);
    }
    info.estimate_content_length = profile.estimate_content_length;
    info.copy_timestamps = profile.copy_timestamps;
    info.enable_subtitles_in_manifest = profile.enable_subtitles_in_manifest;
    info.enable_mpegts_m2ts_mode = profile.enable_mpegts_m2ts_mode;
    info.break_on_non_key_frames = profile.break_on_non_key_frames;
    info.enable_audio_vbr_encoding = profile.enable_audio_vbr_encoding;
    if profile.min_segments > 0 {
        info.min_segments = Some(profile.min_segments);
    }
    if profile.segment_length > 0 {
        info.segment_length = Some(profile.segment_length);
    }
}

/// `GetTranscodeReasonsFromDirectPlayProfile`: whether any direct play
/// profile for the media type takes the container, and with it the
/// codecs. A stream the item lacks counts as supported (Jellyfin reports
/// a missing video stream of an audio file as unsupported when no
/// profile takes the container; ADR 0012).
pub(crate) fn direct_play_failures(
    source: &MediaSource,
    video: Option<&MediaStream>,
    audio: Option<&MediaStream>,
    profiles: &[DirectPlayProfile],
) -> TranscodeReasons {
    let kind = if video.is_none() {
        ProfileType::Audio
    } else {
        ProfileType::Video
    };
    let mut container_supported = false;
    let mut video_supported = video.is_none();
    let mut audio_supported = audio.is_none();
    for profile in profiles {
        if profile.kind != kind
            || !profile_matching::supports_container(profile, source.container.as_deref())
        {
            continue;
        }
        container_supported = true;
        video_supported = video.is_none_or(|video| {
            profile_matching::supports_video_codec(profile, video.codec.as_deref())
        });
        audio_supported = audio.is_none_or(|audio| {
            profile_matching::supports_audio_codec(profile, audio.codec.as_deref())
        });
        if video_supported && audio_supported {
            break;
        }
    }
    let mut reasons = TranscodeReasons::NONE;
    if !container_supported {
        reasons |= TranscodeReasons::ContainerNotSupported;
    }
    if !video_supported {
        reasons |= TranscodeReasons::VideoCodecNotSupported;
    }
    if !audio_supported {
        reasons |= TranscodeReasons::AudioCodecNotSupported;
    }
    reasons
}

/// `GetTranscodeReasonForFailedCondition`.
pub(crate) fn reason_for_failed_condition(condition: &ProfileCondition) -> TranscodeReasons {
    use ConditionProperty as Property;
    match condition.property {
        Property::AudioBitrate => TranscodeReasons::AudioBitrateNotSupported,
        Property::AudioChannels => TranscodeReasons::AudioChannelsNotSupported,
        Property::AudioProfile => TranscodeReasons::AudioProfileNotSupported,
        Property::AudioSampleRate => TranscodeReasons::AudioSampleRateNotSupported,
        Property::Height | Property::Width => TranscodeReasons::VideoResolutionNotSupported,
        Property::IsAnamorphic => TranscodeReasons::AnamorphicVideoNotSupported,
        Property::IsInterlaced => TranscodeReasons::InterlacedVideoNotSupported,
        Property::IsSecondaryAudio => TranscodeReasons::SecondaryAudioNotSupported,
        Property::NumStreams => TranscodeReasons::StreamCountExceedsLimit,
        Property::RefFrames => TranscodeReasons::RefFramesNotSupported,
        Property::VideoBitDepth => TranscodeReasons::VideoBitDepthNotSupported,
        Property::AudioBitDepth => TranscodeReasons::AudioBitDepthNotSupported,
        Property::VideoBitrate => TranscodeReasons::VideoBitrateNotSupported,
        Property::VideoCodecTag => TranscodeReasons::VideoCodecTagNotSupported,
        Property::VideoFramerate => TranscodeReasons::VideoFramerateNotSupported,
        Property::VideoLevel => TranscodeReasons::VideoLevelNotSupported,
        Property::VideoProfile => TranscodeReasons::VideoProfileNotSupported,
        Property::VideoRangeType => TranscodeReasons::VideoRangeTypeNotSupported,
        Property::Has64BitOffsets
        | Property::IsAvc
        | Property::NumAudioStreams
        | Property::NumVideoStreams
        | Property::PacketLength
        | Property::VideoTimestamp => TranscodeReasons::NONE,
    }
}

/// `AggregateFailureConditions`: the reasons for the failed conditions.
pub(crate) fn failure_reasons<'c>(
    failed: impl IntoIterator<Item = &'c ProfileCondition>,
) -> TranscodeReasons {
    let mut reasons = TranscodeReasons::NONE;
    for condition in failed {
        reasons |= reason_for_failed_condition(condition);
    }
    reasons
}

/// `IsBitrateLimitExceeded`: remote sources never exceed it; an unknown
/// bitrate counts as 40 Mbit/s; no limit means `i32::MAX`.
pub(crate) fn is_bitrate_limit_exceeded(
    source: &MediaSource,
    max_bitrate: i32,
    use_peak: bool,
) -> bool {
    if source.is_remote {
        return false;
    }
    let limit = if max_bitrate > 0 {
        max_bitrate
    } else {
        i32::MAX
    };
    checked_bitrate(source, use_peak) > limit
}

/// Whether `source` is over the options' limit for audio or video.
pub(crate) fn over_limit(source: &MediaSource, options: &MediaOptions, is_audio: bool) -> bool {
    is_bitrate_limit_exceeded(
        source,
        options.max_bitrate(is_audio),
        options.use_peak_bitrate,
    )
}

/// Whether the measured peak puts `source` over a limit its average fits
/// (the peak layer changed the decision, ADR 0019).
#[must_use]
pub fn peak_tightens(source: &MediaSource, options: &MediaOptions, is_audio: bool) -> bool {
    let max = options.max_bitrate(is_audio);
    !is_bitrate_limit_exceeded(source, max, false) && is_bitrate_limit_exceeded(source, max, true)
}

/// Whether a transcode decision leaves the video's bit rate as it is:
/// `CanStreamCopyVideo`'s bit rate rule passes at the decision's video
/// bit rate, so the copy carries the source's peaks unchanged.
#[must_use]
pub fn keeps_video_bitrate(info: &StreamInfo<'_>) -> bool {
    let source = info
        .media_source
        .video_stream()
        .and_then(|video| video.bit_rate);
    match (info.video_bitrate, source) {
        (None, _) => true,
        (Some(limit), Some(rate)) => rate <= limit,
        (Some(_), None) => false,
    }
}

/// The bitrate a limit is checked against: the average (40 Mbps when
/// unknown, as Jellyfin assumes), or with `use_peak` the higher of it and
/// the measured peak (ADR 0019: only ever stricter).
#[must_use]
pub fn checked_bitrate(source: &MediaSource, use_peak: bool) -> i32 {
    let average = source.bitrate.unwrap_or(40_000_000);
    match source.peak_bitrate.filter(|_| use_peak) {
        Some(peak) => average.max(peak),
        None => average,
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;

    use super::DecisionError;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::ProfileType;
    use crate::media_options::MediaOptions;
    use crate::media_source::MediaProtocol;
    use crate::media_source::MediaSource;
    use crate::play_method::PlayMethod;
    use crate::stream_info::StreamInfo;

    fn play_profile(container: &str, kind: ProfileType) -> DirectPlayProfile {
        DirectPlayProfile {
            container: container.to_owned(),
            audio_codec: None,
            video_codec: None,
            kind,
        }
    }

    #[test]
    fn single_containers() {
        let profile = DeviceProfile {
            direct_play_profiles: vec![
                play_profile("m4a", ProfileType::Video),
                play_profile("mp4,m4a", ProfileType::Audio),
            ],
            ..DeviceProfile::default()
        };
        let audio = ProfileType::Audio;
        assert_eq!(
            super::single_container(Some("mov,mp4,m4a"), &profile, audio, None).as_deref(),
            Some("mp4")
        );
        assert_eq!(
            super::single_container(Some("mov,mp4,m4a"), &profile, ProfileType::Video, None)
                .as_deref(),
            Some("m4a")
        );
        let only = play_profile("m4a", ProfileType::Audio);
        assert_eq!(
            super::single_container(Some("mov,mp4,m4a"), &profile, audio, Some(&only)).as_deref(),
            Some("m4a")
        );
        assert_eq!(
            super::single_container(Some("mov,3gp"), &profile, audio, None).as_deref(),
            Some("mov,3gp")
        );
        assert_eq!(
            super::single_container(Some("flac"), &profile, audio, None).as_deref(),
            Some("flac")
        );
        assert_eq!(super::single_container(None, &profile, audio, None), None);
    }

    #[test]
    fn bitrate_limit() {
        let mut source = MediaSource::new("a".to_owned());
        assert!(
            super::is_bitrate_limit_exceeded(&source, 8_000_000, false),
            "unknown is 40 Mbit/s"
        );
        assert!(!super::is_bitrate_limit_exceeded(
            &source, 40_000_000, false
        ));
        assert!(!super::is_bitrate_limit_exceeded(&source, 0, false));
        source.bitrate = Some(9_000_000);
        assert!(super::is_bitrate_limit_exceeded(&source, 8_000_000, false));
        source.is_remote = true;
        assert!(!super::is_bitrate_limit_exceeded(&source, 8_000_000, false));
    }

    #[test]
    fn peak_bitrate() {
        let mut source = MediaSource::new("a".to_owned());
        source.bitrate = Some(6_000_000);
        source.peak_bitrate = Some(12_000_000);
        assert!(
            !super::is_bitrate_limit_exceeded(&source, 8_000_000, false),
            "the average fits"
        );
        assert!(
            super::is_bitrate_limit_exceeded(&source, 8_000_000, true),
            "the peak does not"
        );
        assert_eq!(super::checked_bitrate(&source, true), 12_000_000);
        source.peak_bitrate = Some(5_000_000);
        assert_eq!(
            super::checked_bitrate(&source, true),
            6_000_000,
            "never below the average"
        );
        source.bitrate = None;
        assert_eq!(
            super::checked_bitrate(&source, true),
            40_000_000,
            "Jellyfin's assumption"
        );
        assert_eq!(super::checked_bitrate(&source, false), 40_000_000);
        let mut options = MediaOptions::new(crate::DeviceProfile::default());
        options.max_bitrate = Some(8_000_000);
        options.use_peak_bitrate = true;
        source.bitrate = Some(6_000_000);
        source.peak_bitrate = Some(12_000_000);
        assert!(super::peak_tightens(&source, &options, false));
        assert!(super::over_limit(&source, &options, false));
        options.use_peak_bitrate = false;
        assert!(!super::over_limit(&source, &options, false), "switched off");
        options.max_bitrate = Some(20_000_000);
        assert!(!super::peak_tightens(&source, &options, false), "both fit");
        options.max_bitrate = Some(4_000_000);
        assert!(!super::peak_tightens(&source, &options, false), "both over");
    }

    #[test]
    fn validation() {
        let mut options = MediaOptions::new(DeviceProfile::default());
        assert_eq!(
            super::validate(&options, false),
            Err(DecisionError::MissingDeviceId)
        );
        options.device_id = Some(String::new());
        assert_eq!(
            super::validate(&options, false),
            Err(DecisionError::MissingDeviceId)
        );
        options.item_id = Some(ItemId::from_uuid(uuid_one()));
        options.audio_stream_index = Some(1);
        assert_eq!(super::validate(&options, false), Ok(()));
        assert_eq!(
            super::validate(&options, true),
            Err(DecisionError::MissingMediaSourceId("audio"))
        );
        options.audio_stream_index = None;
        options.subtitle_stream_index = Some(2);
        assert_eq!(
            super::validate(&options, true),
            Err(DecisionError::MissingMediaSourceId("subtitle"))
        );
        options.media_source_id = Some("x".to_owned());
        assert_eq!(super::validate(&options, true), Ok(()));
    }

    fn uuid_one() -> uuid::Uuid {
        uuid::Uuid::from_u128(1)
    }

    #[test]
    fn ordering() {
        let source = |id: &str, protocol, bitrate| {
            let mut source = MediaSource::new(id.to_owned());
            source.protocol = protocol;
            source.bitrate = bitrate;
            source
        };
        let sources = [
            source("transcode", MediaProtocol::File, None),
            source("remote", MediaProtocol::Http, None),
            source("stream", MediaProtocol::File, Some(12)),
            source("near", MediaProtocol::File, Some(9)),
            source("play", MediaProtocol::File, None),
        ];
        let methods = [
            PlayMethod::Transcode,
            PlayMethod::DirectPlay,
            PlayMethod::DirectStream,
            PlayMethod::DirectStream,
            PlayMethod::DirectPlay,
        ];
        let infos = |count: usize| -> Vec<StreamInfo<'_>> {
            sources
                .iter()
                .zip(methods)
                .take(count)
                .map(|(source, method)| {
                    let mut info = StreamInfo::new(source, ProfileType::Video);
                    info.play_method = method;
                    info
                })
                .collect()
        };
        let best = |count, max| {
            super::optimal_stream(infos(count), max).map(|info| info.media_source.id.clone())
        };
        assert_eq!(best(5, 10).as_deref(), Some("play"));
        assert_eq!(
            best(4, 10).as_deref(),
            Some("near"),
            "local direct stream beats remote"
        );
        assert_eq!(
            best(4, 0).as_deref(),
            Some("stream"),
            "no limit keeps the order"
        );
        assert_eq!(best(2, 10).as_deref(), Some("remote"));
        assert_eq!(best(1, 10).as_deref(), Some("transcode"));
        assert_eq!(best(0, 10), None);
    }
}
