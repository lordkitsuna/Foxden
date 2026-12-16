//! `StreamBuilder.GetVideoDirectPlayProfile`: the direct play profile a
//! video source plays (or streams) with, ranked across all profiles.

use std::cmp::Reverse;

use foxden_core::MediaStream;

use crate::condition_processor::ConditionError;
use crate::device_profile::DirectPlayProfile;
use crate::device_profile::ProfileType;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::media_options::MediaOptions;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::profile_matching;
use crate::subtitle_decision;
use crate::subtitle_decision::SubtitleTarget;
use crate::transcode_reasons::TranscodeReasons;
use crate::video_compatibility;

/// The streams a direct play is judged on.
pub(crate) struct VideoStreams<'s> {
    pub video: Option<&'s MediaStream>,
    pub audio: Option<&'s MediaStream>,
    /// The audio tracks the decision may pick from.
    pub audio_candidates: Vec<&'s MediaStream>,
    pub subtitle: Option<&'s MediaStream>,
}

/// Which direct methods the request allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Eligibility {
    pub direct_play: bool,
    pub direct_stream: bool,
}

/// The chosen profile and method, or the reasons none fits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectVideo<'p> {
    pub profile: Option<&'p DirectPlayProfile>,
    pub method: Option<PlayMethod>,
    pub audio_stream_index: Option<i32>,
    pub reasons: TranscodeReasons,
}

/// One profile's verdict.
struct Analysis<'p> {
    result: DirectVideo<'p>,
    rank: usize,
}

/// `GetVideoDirectPlayProfile`.
pub(crate) fn direct_play_profile<'p>(
    options: &'p MediaOptions,
    source: &MediaSource,
    streams: &VideoStreams<'_>,
    eligibility: Eligibility,
) -> Result<DirectVideo<'p>, ConditionError> {
    let forced = if options.force_direct_play {
        Some(PlayMethod::DirectPlay)
    } else if options.force_direct_stream {
        Some(PlayMethod::DirectStream)
    } else {
        None
    };
    if let Some(method) = forced {
        return Ok(DirectVideo {
            profile: None,
            method: Some(method),
            audio_stream_index: streams.audio.map(|audio| audio.index),
            reasons: TranscodeReasons::NONE,
        });
    }
    let shared = shared_reasons(options, source, streams)?;
    let mut track_reasons = Vec::new();
    for candidate in &streams.audio_candidates {
        track_reasons.push(video_compatibility::direct_track_failures(
            options, source, candidate,
        )?);
    }
    let video_profiles = options
        .profile
        .direct_play_profiles
        .iter()
        .filter(|profile| profile.kind == ProfileType::Video);
    let mut analyses = Vec::new();
    let mut container_supported = false;
    for profile in video_profiles {
        let analysis = analyse(
            profile,
            source,
            streams,
            &track_reasons,
            shared,
            eligibility,
        );
        container_supported |=
            profile_matching::supports_container(profile, source.container.as_deref());
        analyses.push(analysis);
    }
    Ok(best(analyses, container_supported))
}

/// The first profile with a method in rank order (direct play, then
/// direct stream, then the least severe failures; ties keep the
/// profiles' order), else the first profile's reasons, skipping those
/// that include an unsupported container when another profile supports
/// it.
fn best(mut analyses: Vec<Analysis<'_>>, container_supported: bool) -> DirectVideo<'_> {
    // Jellyfin sorts direct play before direct stream; the rank already
    // does: a direct play has no ranked failure (6), a direct stream
    // always has one unless its only failure, the codec tag, is shared and
    // rules direct play out everywhere.
    analyses.sort_by_key(|analysis| (analysis.result.method.is_none(), Reverse(analysis.rank)));
    if let Some(found) = analyses
        .iter()
        .find(|analysis| analysis.result.method.is_some())
    {
        return found.result.clone();
    }
    let reasons = analyses
        .iter()
        .map(|analysis| analysis.result.reasons)
        .find(|reasons| {
            !container_supported || !reasons.intersects(TranscodeReasons::ContainerNotSupported)
        })
        .filter(|reasons| !reasons.is_empty())
        .unwrap_or(TranscodeReasons::DirectPlayError);
    DirectVideo {
        profile: None,
        method: None,
        audio_stream_index: None,
        reasons,
    }
}

/// The reasons every profile shares: container and video codec
/// conditions, and a subtitle that cannot go along.
#[derive(Debug, Clone, Copy)]
struct SharedReasons {
    container: TranscodeReasons,
    video_codec: TranscodeReasons,
    subtitle: TranscodeReasons,
}

fn shared_reasons(
    options: &MediaOptions,
    source: &MediaSource,
    streams: &VideoStreams<'_>,
) -> Result<SharedReasons, ConditionError> {
    let container = source.container.as_deref();
    let facts = video_compatibility::video_facts(source, streams.video);
    let container_reasons = video_compatibility::container_failures(options, container, &facts)?;
    let video_codec = match streams.video {
        Some(video) => {
            video_compatibility::video_codec_failures(options, container, video, &facts)?
        }
        None => TranscodeReasons::NONE,
    };
    let subtitle = match streams.subtitle {
        Some(subtitle) => {
            let target = SubtitleTarget {
                play_method: PlayMethod::DirectPlay,
                container,
                sub_protocol: None,
            };
            let profiles = &options.profile.subtitle_profiles;
            let method =
                subtitle_decision::subtitle_profile(source, subtitle, profiles, target).method;
            // Jellyfin also lets `Drop` through; no subtitle profile choice
            // returns it.
            if matches!(
                method,
                SubtitleDeliveryMethod::External | SubtitleDeliveryMethod::Embed
            ) {
                TranscodeReasons::NONE
            } else {
                TranscodeReasons::SubtitleCodecNotSupported
            }
        }
        None => TranscodeReasons::NONE,
    };
    Ok(SharedReasons {
        container: container_reasons,
        video_codec,
        subtitle,
    })
}

/// One profile's failures and method: codec-condition failures count
/// only when the codec itself is supported; direct streaming ignores
/// container and audio failures.
fn analyse<'p>(
    profile: &'p DirectPlayProfile,
    source: &MediaSource,
    streams: &VideoStreams<'_>,
    track_reasons: &[TranscodeReasons],
    shared: SharedReasons,
    eligibility: Eligibility,
) -> Analysis<'p> {
    let mut reasons = shared.container | shared.subtitle;
    if !profile_matching::supports_container(profile, source.container.as_deref()) {
        reasons |= TranscodeReasons::ContainerNotSupported;
    }
    let video_codec = streams.video.and_then(|video| video.codec.as_deref());
    if profile_matching::supports_video_codec(profile, video_codec) {
        reasons |= shared.video_codec;
    } else {
        reasons |= TranscodeReasons::VideoCodecNotSupported;
    }
    let mut selected = None;
    if !streams.audio_candidates.is_empty() {
        let found = streams
            .audio_candidates
            .iter()
            .zip(track_reasons)
            .find(|(audio, _)| {
                profile_matching::supports_audio_codec(profile, audio.codec.as_deref())
            });
        match found {
            Some((audio, track)) => {
                selected = Some(audio.index);
                reasons |= *track;
            }
            None => reasons |= TranscodeReasons::AudioCodecNotSupported,
        }
    }
    let method = if reasons.is_empty() && eligibility.direct_play && source.supports_direct_play {
        Some(PlayMethod::DirectPlay)
    } else if reasons
        .difference(TranscodeReasons::DIRECT_STREAM)
        .is_empty()
        && eligibility.direct_stream
        && source.supports_direct_stream
    {
        Some(PlayMethod::DirectStream)
    } else {
        None
    };
    Analysis {
        rank: rank(reasons),
        result: DirectVideo {
            profile: Some(profile),
            method,
            audio_stream_index: selected,
            reasons,
        },
    }
}

/// `GetRank`: 1 for a video codec failure, then video conditions, the
/// audio codec, audio conditions, the container; 6 for none of these.
fn rank(reasons: TranscodeReasons) -> usize {
    let rankings = [
        TranscodeReasons::VideoCodecNotSupported,
        TranscodeReasons::VIDEO_CODEC,
        TranscodeReasons::AudioCodecNotSupported,
        TranscodeReasons::AUDIO_CODEC,
        TranscodeReasons::CONTAINER,
    ];
    rankings
        .iter()
        .position(|group| reasons.intersects(*group))
        .map_or(rankings.len() + 1, |index| index + 1)
}
