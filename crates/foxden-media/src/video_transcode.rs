//! Video transcoding and direct streaming: the transcoding profile
//! (`GetVideoTranscodeProfile`) and the stream settings
//! (`BuildStreamVideoItem`, `GetAudioBitrate`).

use foxden_core::MediaStream;

use crate::audio_decision;
use crate::condition_processor;
use crate::condition_processor::AudioFacts;
use crate::condition_processor::ConditionError;
use crate::container_helper;
use crate::device_profile::CodecProfile;
use crate::device_profile::CodecType;
use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::device_profile::TranscodingProfile;
use crate::media_options::MediaOptions;
use crate::media_source::MediaSource;
use crate::profile_matching;
use crate::stream_info::StreamInfo;
use crate::transcode_reasons::TranscodeReasons;
use crate::transcoding_conditions;
use crate::transcoding_conditions::ConditionScope;
use crate::video_compatibility;
use crate::video_range;

/// Video codecs an HLS stream may carry.
const HLS_VIDEO_CODECS: [&str; 4] = ["h264", "hevc", "vp9", "av1"];
/// Audio codecs in HLS MPEG-TS segments.
const HLS_TS_AUDIO_CODECS: [&str; 4] = ["aac", "ac3", "eac3", "mp3"];
/// Audio codecs in HLS fMP4 segments.
const HLS_MP4_AUDIO_CODECS: [&str; 9] = [
    "aac", "ac3", "eac3", "mp3", "alac", "flac", "opus", "dts", "truehd",
];

/// `GetVideoTranscodeProfile`: the video transcoding profile for the
/// context that copies most (the video first, then the audio as it is,
/// then audio another codec carries without failures); ties keep the
/// profiles' order.
pub(crate) fn transcoding_profile<'p>(
    source: &MediaSource,
    options: &'p MediaOptions,
    video: Option<&MediaStream>,
    audio: Option<&MediaStream>,
) -> Result<Option<&'p TranscodingProfile>, ConditionError> {
    if !(source.supports_transcoding || source.supports_direct_stream) {
        return Ok(None);
    }
    let mut best: Option<(&TranscodingProfile, (u8, u8))> = None;
    for profile in &options.profile.transcoding_profiles {
        let usable = profile.kind == ProfileType::Video
            && profile.context == options.context
            && (!source.use_most_compatible_transcoding_profile
                || profile.container.eq_ignore_ascii_case("ts"));
        if !usable {
            continue;
        }
        let rank = (
            video_rank(source, options, profile, video)?,
            audio_rank(options, profile, audio)?,
        );
        if best.is_none_or(|(_, best_rank)| rank < best_rank) {
            best = Some((profile, rank));
        }
    }
    Ok(best.map(|(profile, _)| profile))
}

/// 1 when the video can be copied, 2 when the codec matches but fails
/// conditions, 3 otherwise.
fn video_rank(
    source: &MediaSource,
    options: &MediaOptions,
    profile: &TranscodingProfile,
    video: Option<&MediaStream>,
) -> Result<u8, ConditionError> {
    let Some(video) = video else {
        return Ok(3);
    };
    let listed =
        container_helper::contains_container(Some(&profile.video_codec), video.codec.as_deref());
    if !options.allow_video_stream_copy || !listed {
        return Ok(3);
    }
    let facts = video_compatibility::video_facts(source, Some(video));
    let failures = video_compatibility::video_codec_failures(
        options,
        Some(&profile.container),
        video,
        &facts,
    )?;
    Ok(if failures.is_empty() { 1 } else { 2 })
}

/// 1 when the audio can be copied, 2 when a listed codec takes it
/// without failures, 3 otherwise.
fn audio_rank(
    options: &MediaOptions,
    profile: &TranscodingProfile,
    audio: Option<&MediaStream>,
) -> Result<u8, ConditionError> {
    let Some(audio) = audio.filter(|_| options.allow_audio_stream_copy) else {
        return Ok(3);
    };
    let mut rank = 3;
    for codec in container_helper::split(Some(&profile.audio_codec)) {
        let failures = video_compatibility::track_failures(
            options,
            Some(&profile.container),
            audio,
            Some(codec),
            false,
        )?;
        if failures.is_empty() {
            let same = audio
                .codec
                .as_deref()
                .is_some_and(|input| codec.eq_ignore_ascii_case(input));
            rank = rank.min(if same { 1 } else { 2 });
        }
        if rank == 1 {
            break;
        }
    }
    Ok(rank)
}

/// The streams and limits a stream build works from.
pub(crate) struct StreamTarget<'a, 's> {
    pub video: Option<&'s MediaStream>,
    pub audio: Option<&'s MediaStream>,
    pub audio_candidates: &'a [&'s MediaStream],
    /// The output container and codecs (a direct play or transcoding
    /// profile's).
    pub container: Option<&'a str>,
    pub video_codec: Option<&'a str>,
    pub audio_codec: Option<&'a str>,
}

/// `BuildStreamVideoItem`: codecs, codec options and limits for a direct
/// stream or transcode.
pub(crate) fn build_stream(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    target: &StreamTarget<'_, '_>,
) -> Result<(), ConditionError> {
    let source = info.media_source;
    let is_hls = info.sub_protocol == StreamProtocol::Hls;
    set_video_codecs(info, target, is_hls);
    let qualifier = target.video.and_then(|video| video.codec.clone());
    let qualifier = qualifier.as_deref();
    let chosen = choose_audio(info, options, target, qualifier)?;
    let channels_exceed_limit = chosen.channels_exceed_limit;
    let audio = match (&chosen.capped, chosen.stream) {
        (Some(capped), Some(audio)) if capped.index == audio.index => Some(capped),
        _ => chosen.stream,
    };
    apply_video_profiles(info, options, target)?;
    info.global_max_audio_channels = if channels_exceed_limit {
        info.transcoding_max_audio_channels
    } else {
        options.max_audio_channels
    };
    let audio_bitrate = audio_bitrate(
        options.max_bitrate(true),
        &info.target_audio_codec(),
        audio,
        info,
    );
    info.audio_bitrate = Some(
        info.audio_bitrate
            .unwrap_or(audio_bitrate)
            .min(audio_bitrate),
    );
    apply_audio_profiles(info, options, source, audio, target.container)?;
    let available = options
        .max_bitrate(false)
        .saturating_sub(info.audio_bitrate.unwrap_or_default());
    let current = info.video_bitrate.unwrap_or(available);
    info.video_bitrate = Some(available.min(current).max(64_000));
    Ok(())
}

/// The audio stream a direct stream or transcode starts from.
struct ChosenAudio<'s> {
    /// The track copied as it is, else the default track.
    stream: Option<&'s MediaStream>,
    /// The target track with Jellyfin's channel cap written onto it.
    capped: Option<MediaStream>,
    channels_exceed_limit: bool,
}

/// The output audio codecs (the source's when none is listed; HLS only
/// carries some).
fn output_audio_codecs(info: &StreamInfo<'_>, target: &StreamTarget<'_, '_>) -> Vec<String> {
    let is_hls = info.sub_protocol == StreamProtocol::Hls;
    let mut audio_codecs: Vec<String> = owned(container_helper::split(target.audio_codec));
    if audio_codecs.is_empty()
        && let Some(codec) = target.audio.and_then(|audio| audio.codec.clone())
    {
        audio_codecs.push(codec);
    }
    if is_hls {
        let allowed: &[&str] = if info
            .container
            .as_deref()
            .is_some_and(|container| container.eq_ignore_ascii_case("mp4"))
        {
            &HLS_MP4_AUDIO_CODECS
        } else {
            &HLS_TS_AUDIO_CODECS
        };
        audio_codecs.retain(|codec| allowed.contains(&codec.as_str()));
    }
    audio_codecs
}

/// Picks the first candidate track in an output codec: copied when it
/// fits the limits, else the reasons why not.
fn choose_audio<'s>(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    target: &StreamTarget<'_, 's>,
    video_codec: Option<&str>,
) -> Result<ChosenAudio<'s>, ConditionError> {
    let audio_codecs = output_audio_codecs(info, target);
    let supported = target.audio_candidates.iter().copied().find(|stream| {
        container_helper::split(stream.codec.as_deref())
            .iter()
            .any(|codec| {
                audio_codecs
                    .iter()
                    .any(|listed| listed.eq_ignore_ascii_case(codec))
            })
    });
    let channel_limit = info.transcoding_max_audio_channels.unwrap_or(i32::MAX);
    let channels_exceed_limit = supported.is_some_and(|stream| {
        stream
            .audio
            .channels
            .is_some_and(|channels| channels > channel_limit)
    });
    let direct_failures = match supported {
        Some(stream) => {
            video_compatibility::track_failures(options, target.container, stream, None, false)?
        }
        None => TranscodeReasons::NONE,
    };
    info.transcode_reasons |= direct_failures;
    let copies_audio = !channels_exceed_limit
        && direct_failures.is_empty()
        && !info
            .transcode_reasons
            .intersects(TranscodeReasons::ContainerBitrateExceedsLimit);
    let direct_audio = supported.filter(|_| copies_audio);
    // Jellyfin writes the limit onto the target audio stream, which later
    // reads then see.
    let mut capped = None;
    if channels_exceed_limit && let Some(target_audio) = info.target_audio_stream() {
        info.transcode_reasons |= TranscodeReasons::AudioChannelsNotSupported;
        info.capped_source_channels = info.transcoding_max_audio_channels;
        let mut stream = target_audio.clone();
        stream.audio.channels = info.transcoding_max_audio_channels;
        capped = Some(stream);
    }
    info.audio_codecs = audio_codecs;
    let mut audio = target.audio;
    if let Some(direct) = direct_audio {
        audio = Some(direct);
        copy_audio_options(info, direct, video_codec);
    }
    Ok(ChosenAudio {
        stream: audio,
        capped,
        channels_exceed_limit,
    })
}

fn owned(values: Vec<&str>) -> Vec<String> {
    values.into_iter().map(str::to_owned).collect()
}

/// The output video codecs (the source's when none is listed; HLS only
/// carries some) and the video codec options copied from the source.
fn set_video_codecs(info: &mut StreamInfo<'_>, target: &StreamTarget<'_, '_>, is_hls: bool) {
    let mut video_codecs = owned(container_helper::split(target.video_codec));
    if video_codecs.is_empty()
        && let Some(codec) = target.video.and_then(|video| video.codec.clone())
    {
        video_codecs.push(codec);
    }
    if is_hls {
        video_codecs.retain(|codec| HLS_VIDEO_CODECS.contains(&codec.as_str()));
    }
    info.video_codecs = video_codecs;
    info.max_framerate = target.video.and_then(video_range::reference_frame_rate);
    let Some(video) = target.video else {
        return;
    };
    let qualifier = video.codec.as_deref();
    if let Some(level) = video.level {
        info.set_option(qualifier, "level", level.to_string());
    }
    if let Some(bit_depth) = video.bit_depth {
        info.set_option(qualifier, "videobitdepth", bit_depth.to_string());
    }
    if let Some(profile) = video
        .profile
        .as_deref()
        .filter(|profile| !profile.is_empty())
    {
        info.set_option(qualifier, "profile", profile.to_lowercase());
    }
}

/// The copied audio stream's settings. Jellyfin qualifies the channel
/// count with the video codec.
fn copy_audio_options(info: &mut StreamInfo<'_>, audio: &MediaStream, video_codec: Option<&str>) {
    info.audio_stream_index = Some(audio.index);
    info.audio_codecs = audio.codec.iter().cloned().collect();
    info.audio_sample_rate = audio.audio.sample_rate;
    let channels = audio.audio.channels.map(|channels| channels.to_string());
    info.set_option(video_codec, "audiochannels", channels.unwrap_or_default());
    let codec = audio.codec.as_deref();
    if let Some(profile) = audio
        .profile
        .as_deref()
        .filter(|profile| !profile.is_empty())
    {
        info.set_option(codec, "profile", profile.to_lowercase());
    }
    if let Some(level) = audio.level.filter(|level| *level != 0.0) {
        info.set_option(codec, "level", level.to_string());
    }
}

/// The codec profiles of `kind` that apply to any output codec and whose
/// apply conditions hold, last first (the first profile wins).
fn applied_profiles<'p>(
    profiles: &'p [CodecProfile],
    kind: CodecType,
    codecs: &[String],
    container: Option<&str>,
    use_sub_container: bool,
    holds: impl Fn(&CodecProfile) -> Result<bool, ConditionError>,
) -> Result<Vec<&'p CodecProfile>, ConditionError> {
    let codecs: Vec<&str> = codecs.iter().map(String::as_str).collect();
    let mut applied = Vec::new();
    for profile in profiles {
        let applies = profile.kind == kind
            && profile_matching::codec_profile_applies_to_any(
                profile,
                &codecs,
                container,
                use_sub_container,
            );
        if applies && holds(profile)? {
            applied.push(profile);
        }
    }
    applied.reverse();
    Ok(applied)
}

/// Video codec profiles' conditions, for every output codec they cover.
fn apply_video_profiles(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    target: &StreamTarget<'_, '_>,
) -> Result<(), ConditionError> {
    let facts = video_compatibility::video_facts(info.media_source, target.video);
    let use_sub_container = info.sub_protocol == StreamProtocol::Hls;
    let codecs = info.video_codecs.clone();
    let applied = applied_profiles(
        &options.profile.codec_profiles,
        CodecType::Video,
        &codecs,
        target.container,
        use_sub_container,
        |profile| video_compatibility::all_video_conditions_hold(&profile.apply_conditions, &facts),
    )?;
    for profile in applied {
        for codec in &codecs {
            if profile_matching::codec_profile_applies(
                profile,
                codec,
                target.container,
                use_sub_container,
            ) {
                transcoding_conditions::apply(
                    info,
                    &profile.conditions,
                    ConditionScope::all(Some(codec)),
                );
            }
        }
    }
    Ok(())
}

/// Video-audio codec profiles' conditions, for the first output codec
/// each covers.
fn apply_audio_profiles(
    info: &mut StreamInfo<'_>,
    options: &MediaOptions,
    source: &MediaSource,
    audio: Option<&MediaStream>,
    container: Option<&str>,
) -> Result<(), ConditionError> {
    let is_secondary = audio.and_then(|audio| source.is_secondary_audio(audio));
    let facts = match audio {
        Some(audio) => video_compatibility::track_facts(audio, is_secondary),
        None => AudioFacts::default(),
    };
    let codecs = info.audio_codecs.clone();
    let applied = applied_profiles(
        &options.profile.codec_profiles,
        CodecType::VideoAudio,
        &codecs,
        container,
        false,
        |profile| {
            audio_decision::all_hold(&profile.apply_conditions, |condition| {
                condition_processor::video_audio_condition(condition, &facts)
            })
        },
    )?;
    for profile in applied {
        if let Some(codec) = codecs
            .iter()
            .find(|codec| profile_matching::codec_profile_applies(profile, codec, container, false))
        {
            transcoding_conditions::apply(
                info,
                &profile.conditions,
                ConditionScope::all(Some(codec)),
            );
        }
    }
    Ok(())
}

/// `GetDefaultAudioBitrate`: Jellyfin's bitrate for a codec and channel
/// count.
fn default_audio_bitrate(codec: Option<&str>, channels: Option<i32>) -> i32 {
    let channels = channels.unwrap_or(0);
    let is = |names: &[&str]| {
        codec.is_some_and(|codec| names.iter().any(|name| codec.eq_ignore_ascii_case(name)))
    };
    let (mono, stereo, surround) = if is(&["aac", "mp3", "ac3", "eac3"]) {
        (128_000, 384_000, 640_000)
    } else if is(&["flac", "alac"]) {
        (768_000, 1_536_000, 3_584_000)
    } else {
        return 192_000;
    };
    if channels < 2 {
        mono
    } else if channels >= 6 {
        surround
    } else {
        stereo
    }
}

/// `GetAudioBitrate`: the default for the target codec and channels
/// (lower when down-mixing or changing codec, else the source's), capped
/// for the total bitrate and for low-bitrate mono.
fn audio_bitrate(
    max_total_bitrate: i32,
    target_codecs: &[String],
    audio: Option<&MediaStream>,
    info: &StreamInfo<'_>,
) -> i32 {
    let target_codec = target_codecs.first().map(String::as_str);
    let target_channels = info.target_audio_channels(target_codec);
    let mut encoder_limit = i32::MAX;
    let mut bitrate = match audio {
        None => 192_000,
        Some(audio) => {
            let channels = audio.audio.channels;
            if audio.audio.channels == Some(1) && audio.bit_rate.unwrap_or(0) < 64_000 {
                encoder_limit = 64_000;
            }
            let other_codec = audio.codec.as_deref().is_some_and(|codec| {
                !codec.is_empty()
                    && !target_codecs.is_empty()
                    && !target_codecs
                        .iter()
                        .any(|target| target.eq_ignore_ascii_case(codec))
            });
            match (channels, target_channels) {
                (Some(channels), Some(target)) if channels > target => {
                    default_audio_bitrate(target_codec, Some(target))
                }
                (Some(channels), Some(_)) if other_codec => {
                    default_audio_bitrate(target_codec, Some(channels))
                }
                _ => audio
                    .bit_rate
                    .unwrap_or_else(|| default_audio_bitrate(target_codec, target_channels)),
            }
        }
    };
    if max_total_bitrate > 0 {
        bitrate = bitrate.min(max_audio_bitrate_for_total(max_total_bitrate));
    }
    bitrate.min(encoder_limit)
}

/// `GetMaxAudioBitrateForTotalBitrate`.
fn max_audio_bitrate_for_total(total: i32) -> i32 {
    const STEPS: [(i32, i32); 8] = [
        (640_000, 128_000),
        (2_000_000, 384_000),
        (3_000_000, 448_000),
        (4_000_000, 640_000),
        (5_000_000, 768_000),
        (10_000_000, 1_536_000),
        (15_000_000, 2_304_000),
        (20_000_000, 3_584_000),
    ];
    STEPS
        .iter()
        .find(|(limit, _)| total <= *limit)
        .map_or(7_168_000, |(_, bitrate)| *bitrate)
}
