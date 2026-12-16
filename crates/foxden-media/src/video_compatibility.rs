//! Why a video source's container, video stream or audio tracks cannot be
//! played as they are (`StreamBuilder`'s `CheckVideoConditions` and
//! `GetCompatibility*` for video).

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TransportStreamTimestamp;

use crate::audio_decision;
use crate::condition_processor;
use crate::condition_processor::AudioFacts;
use crate::condition_processor::ConditionError;
use crate::condition_processor::VideoFacts;
use crate::device_profile::CodecType;
use crate::device_profile::ProfileCondition;
use crate::device_profile::ProfileType;
use crate::media_options::MediaOptions;
use crate::media_source::MediaSource;
use crate::profile_matching;
use crate::stream_builder;
use crate::transcode_reasons::TranscodeReasons;
use crate::video_range;

/// What video conditions are checked against: the video stream's
/// properties (unknown without one; the frame rate is then 0) and the
/// source's stream counts.
pub(crate) fn video_facts(source: &MediaSource, video: Option<&MediaStream>) -> VideoFacts {
    let count = |kind| source.stream_count(kind);
    VideoFacts {
        width: video.and_then(|video| video.video.width),
        height: video.and_then(|video| video.video.height),
        bit_depth: video.and_then(|video| video.bit_depth),
        bitrate: video.and_then(|video| video.bit_rate),
        profile: video.and_then(|video| video.profile.clone()),
        range_type: video.map(|video| video_range::video_color_range(video).1),
        level: video.and_then(|video| video.level),
        framerate: Some(
            video
                .and_then(video_range::reference_frame_rate)
                .unwrap_or(0.0),
        ),
        packet_length: None,
        timestamp: match video {
            Some(_) => source.timestamp,
            None => Some(TransportStreamTimestamp::None),
        },
        is_anamorphic: video.and_then(|video| video.video.is_anamorphic),
        is_interlaced: video.map(|video| video.video.is_interlaced),
        ref_frames: video.and_then(|video| video.video.ref_frames),
        num_streams: i32::try_from(source.streams.len()).unwrap_or(i32::MAX),
        num_video_streams: count(MediaStreamType::Video),
        num_audio_streams: count(MediaStreamType::Audio),
        codec_tag: video.and_then(|video| video.codec_tag.clone()),
        is_avc: video.and_then(|video| video.video.is_avc),
    }
}

/// `CheckVideoConditions`: the conditions `facts` fail.
pub(crate) fn failed_video_conditions<'c>(
    conditions: &'c [ProfileCondition],
    facts: &VideoFacts,
) -> Result<Vec<&'c ProfileCondition>, ConditionError> {
    let mut failed = Vec::new();
    for condition in conditions {
        if !condition_processor::video_condition(condition, facts)? {
            failed.push(condition);
        }
    }
    Ok(failed)
}

/// `GetCompatibilityContainer`: the failed conditions of video container
/// profiles for `container`.
pub(crate) fn container_failures(
    options: &MediaOptions,
    container: Option<&str>,
    facts: &VideoFacts,
) -> Result<TranscodeReasons, ConditionError> {
    let mut reasons = TranscodeReasons::NONE;
    for profile in &options.profile.container_profiles {
        let applies = profile.kind == ProfileType::Video
            && profile_matching::container_profile_applies(
                profile,
                container.unwrap_or_default(),
                false,
            );
        if applies {
            reasons |= stream_builder::failure_reasons(failed_video_conditions(
                &profile.conditions,
                facts,
            )?);
        }
    }
    Ok(reasons)
}

/// `GetCompatibilityVideoCodec`: the failed conditions of the video codec
/// profiles for the stream's codec in `container` whose apply conditions
/// hold.
pub(crate) fn video_codec_failures(
    options: &MediaOptions,
    container: Option<&str>,
    video: &MediaStream,
    facts: &VideoFacts,
) -> Result<TranscodeReasons, ConditionError> {
    let codec = video.codec.as_deref().unwrap_or_default();
    let mut reasons = TranscodeReasons::NONE;
    for profile in &options.profile.codec_profiles {
        let applies = profile.kind == CodecType::Video
            && profile_matching::codec_profile_applies(profile, codec, container, false);
        if !applies || !all_video_conditions_hold(&profile.apply_conditions, facts)? {
            continue;
        }
        reasons |=
            stream_builder::failure_reasons(failed_video_conditions(&profile.conditions, facts)?);
    }
    Ok(reasons)
}

/// Whether every condition holds, stopping at the first that fails.
pub(crate) fn all_video_conditions_hold(
    conditions: &[ProfileCondition],
    facts: &VideoFacts,
) -> Result<bool, ConditionError> {
    audio_decision::all_hold(conditions, |condition| {
        condition_processor::video_condition(condition, facts)
    })
}

/// What a video's audio track is checked against.
pub(crate) fn track_facts(audio: &MediaStream, is_secondary: Option<bool>) -> AudioFacts {
    AudioFacts {
        profile: audio.profile.clone(),
        is_secondary,
        ..audio_decision::audio_facts(audio)
    }
}

/// `GetProfileConditionsForVideoAudio`: the failed conditions of the
/// video-audio codec profiles for `codec` in `container` whose apply
/// conditions hold.
pub(crate) fn failed_track_conditions<'p>(
    options: &'p MediaOptions,
    container: Option<&str>,
    codec: Option<&str>,
    facts: &AudioFacts,
) -> Result<Vec<&'p ProfileCondition>, ConditionError> {
    let check =
        |condition: &ProfileCondition| condition_processor::video_audio_condition(condition, facts);
    audio_decision::codec_conditions(
        &options.profile.codec_profiles,
        CodecType::VideoAudio,
        container,
        codec,
        check,
        true,
    )
}

/// `GetCompatibilityAudioCodec` for a video's audio track, as it is or
/// transcoded to `codec`.
pub(crate) fn track_failures(
    options: &MediaOptions,
    container: Option<&str>,
    audio: &MediaStream,
    codec: Option<&str>,
    is_secondary: bool,
) -> Result<TranscodeReasons, ConditionError> {
    let facts = track_facts(audio, Some(is_secondary));
    let codec = codec.or(audio.codec.as_deref());
    let failed = failed_track_conditions(options, container, codec, &facts)?;
    Ok(stream_builder::failure_reasons(failed))
}

/// `GetCompatibilityAudioCodecDirect`: [`track_failures`] as it is, and
/// `AudioIsExternal` for a track from another file.
pub(crate) fn direct_track_failures(
    options: &MediaOptions,
    source: &MediaSource,
    audio: &MediaStream,
) -> Result<TranscodeReasons, ConditionError> {
    let is_secondary = source.is_secondary_audio(audio).unwrap_or(false);
    let mut reasons = track_failures(
        options,
        source.container.as_deref(),
        audio,
        None,
        is_secondary,
    )?;
    if audio.is_external {
        reasons |= TranscodeReasons::AudioIsExternal;
    }
    Ok(reasons)
}
