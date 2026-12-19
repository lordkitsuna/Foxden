//! `DeviceProfile`: the device profile the player sends with
//! `PlaybackInfo`, in the shape jellyfin-web's `browserDeviceProfile`
//! builds for a browser with the same support (ADR 0034): direct play for
//! MP4, WebM and (where the browser plays it) Matroska with the codecs it
//! plays, HLS transcoding in fMP4 (what our loader can feed to Media
//! Source Extensions; native HLS too), progressive audio transcodes,
//! H.264 limits browsers share, and WebVTT subtitles delivered apart (ASS
//! and SSA too when our renderer draws them, ADR 0036). The user's limits
//! (`ProfileLimits`) bound the audio channels and the video width as
//! jellyfin-web's `browserDeviceProfile` and `apphost` bound them.
//! Only the fields the server reads are sent (ADR 0032: small structs).

use serde::Serialize;

use crate::media_support::MediaSupport;
use crate::profile_limits::ProfileLimits;

/// jellyfin-web's default bit rate limit ("auto": 120 Mbit/s).
pub const MAX_STREAMING_BITRATE: u32 = 120_000_000;
const MAX_STATIC_BITRATE: u32 = 100_000_000;
const MUSIC_TRANSCODING_BITRATE: u32 = 384_000;
/// Speakers jellyfin-web assumes outside TVs and consoles.
const AUDIO_CHANNELS: &str = "2";

/// A device profile (`DeviceProfile`), the parts we fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DeviceProfile {
    pub max_streaming_bitrate: u32,
    pub max_static_bitrate: u32,
    pub music_streaming_transcoding_bitrate: u32,
    pub direct_play_profiles: Vec<DirectPlayProfile>,
    pub transcoding_profiles: Vec<TranscodingProfile>,
    pub codec_profiles: Vec<CodecProfile>,
    pub subtitle_profiles: Vec<SubtitleProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DirectPlayProfile {
    pub container: String,
    pub r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TranscodingProfile {
    pub container: &'static str,
    pub r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    pub audio_codec: String,
    pub context: &'static str,
    pub protocol: &'static str,
    pub max_audio_channels: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_segments: Option<&'static str>,
    pub break_on_non_key_frames: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<ProfileCondition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CodecProfile {
    pub r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<&'static str>,
    pub conditions: Vec<ProfileCondition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProfileCondition {
    pub condition: &'static str,
    pub property: &'static str,
    pub value: String,
    pub is_required: bool,
}

impl ProfileCondition {
    /// An optional condition (`IsRequired: false`).
    fn optional(condition: &'static str, property: &'static str, value: &str) -> Self {
        Self {
            condition,
            property,
            value: value.to_owned(),
            is_required: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SubtitleProfile {
    pub format: &'static str,
    pub method: &'static str,
}

impl DeviceProfile {
    /// The profile for a browser with `support`, within `limits`.
    pub fn for_browser(support: &MediaSupport, limits: ProfileLimits) -> Self {
        let video_codecs = video_codecs(support);
        let audio_codecs = video_audio_codecs(support);
        let mut direct_play = Vec::new();
        let webm_video = joined(&[
            ("vp8", support.vp8),
            ("vp9", support.vp9),
            ("av1", support.av1),
        ]);
        if !webm_video.is_empty() {
            direct_play.push(DirectPlayProfile {
                container: "webm".to_owned(),
                r#type: "Video",
                video_codec: Some(webm_video),
                audio_codec: Some(joined(&[("vorbis", true), ("opus", support.opus)])),
            });
        }
        if !video_codecs.is_empty() {
            let mut containers = vec!["mp4,m4v"];
            if support.mkv {
                containers.push("mkv");
            }
            for container in containers {
                direct_play.push(DirectPlayProfile {
                    container: container.to_owned(),
                    r#type: "Video",
                    video_codec: Some(video_codecs.clone()),
                    audio_codec: Some(audio_codecs.clone()),
                });
            }
        }
        direct_play.extend(audio_direct_play(support));
        Self {
            max_streaming_bitrate: MAX_STREAMING_BITRATE,
            max_static_bitrate: MAX_STATIC_BITRATE,
            music_streaming_transcoding_bitrate: MUSIC_TRANSCODING_BITRATE,
            direct_play_profiles: direct_play,
            transcoding_profiles: transcoding_profiles(support, limits),
            codec_profiles: codec_profiles(support, limits),
            subtitle_profiles: subtitle_profiles(support),
        }
    }
}

/// WebVTT delivered apart unless everything is burned in, and ASS/SSA
/// too when our renderer draws them (jellyfin-web's order).
fn subtitle_profiles(support: &MediaSupport) -> Vec<SubtitleProfile> {
    let mut formats = Vec::new();
    if support.text_subtitles {
        formats.push("vtt");
    }
    if support.ass_subtitles {
        formats.extend(["ass", "ssa"]);
    }
    formats
        .into_iter()
        .map(|format| SubtitleProfile {
            format,
            method: "External",
        })
        .collect()
}

/// The video codecs the browser plays in MP4, H.264 first (direct play;
/// transcodes order theirs as jellyfin-web does).
fn video_codecs(support: &MediaSupport) -> String {
    joined(&[
        ("h264", support.h264),
        ("hevc", support.hevc),
        ("vp9", support.vp9),
        ("av1", support.av1),
    ])
}

/// The audio codecs the browser plays beside video, AAC first.
fn video_audio_codecs(support: &MediaSupport) -> String {
    joined(&[
        ("aac", support.aac),
        ("mp3", support.mp3),
        ("ac3", support.ac3),
        ("eac3", support.eac3),
        ("opus", support.opus),
        ("flac", support.flac),
    ])
}

/// Audio files the browser plays as they are.
fn audio_direct_play(support: &MediaSupport) -> Vec<DirectPlayProfile> {
    let formats = [
        ("opus", support.opus),
        ("mp3", support.mp3),
        ("aac", support.aac),
        ("flac", support.flac),
        ("webma", support.opus || support.vorbis),
        ("wav", true),
        ("ogg", support.vorbis || support.opus),
    ];
    let mut profiles = Vec::new();
    for (format, supported) in formats {
        if supported {
            profiles.push(DirectPlayProfile {
                container: format.to_owned(),
                r#type: "Audio",
                video_codec: None,
                audio_codec: None,
            });
        }
    }
    if support.aac {
        for container in ["m4a", "m4b"] {
            profiles.push(DirectPlayProfile {
                container: container.to_owned(),
                r#type: "Audio",
                video_codec: None,
                audio_codec: Some("aac".to_owned()),
            });
        }
    }
    profiles
}

/// HLS in fMP4 for video and audio where the browser can take it, then
/// progressive audio.
/// The user's channel limit is every profile's; their width limit, the
/// video profile's.
fn transcoding_profiles(support: &MediaSupport, limits: ProfileLimits) -> Vec<TranscodingProfile> {
    let channels = limits.audio_channels.map_or_else(
        || AUDIO_CHANNELS.to_owned(),
        |channels| channels.to_string(),
    );
    let hls = support.native_hls || support.mse_fmp4;
    // Our loader cuts at keyframes; native players manage either way.
    let break_on_non_key_frames = !support.native_hls;
    let hls_audio = joined(&[
        ("aac", support.aac),
        ("opus", support.opus),
        ("flac", support.flac),
    ]);
    let mut profiles = Vec::new();
    if hls {
        profiles.push(TranscodingProfile {
            container: "mp4",
            r#type: "Audio",
            video_codec: None,
            audio_codec: "aac".to_owned(),
            context: "Streaming",
            protocol: "hls",
            max_audio_channels: channels.clone(),
            min_segments: Some("1"),
            break_on_non_key_frames,
            conditions: Vec::new(),
        });
    }
    for format in ["aac", "mp3", "opus"] {
        profiles.push(TranscodingProfile {
            container: format,
            r#type: "Audio",
            video_codec: None,
            audio_codec: format.to_owned(),
            context: "Streaming",
            protocol: "http",
            max_audio_channels: channels.clone(),
            min_segments: None,
            break_on_non_key_frames: false,
            conditions: Vec::new(),
        });
    }
    let transcode_codecs = preferred_first(
        &transcode_video_codecs(support),
        limits.preferred_video_codec,
    );
    if hls && !transcode_codecs.is_empty() {
        profiles.push(TranscodingProfile {
            container: "mp4",
            r#type: "Video",
            video_codec: Some(transcode_codecs),
            audio_codec: preferred_first(&hls_audio, limits.preferred_audio_codec),
            context: "Streaming",
            protocol: "hls",
            max_audio_channels: channels,
            min_segments: Some("1"),
            break_on_non_key_frames,
            conditions: width_limit(limits.max_width),
        });
    }
    profiles
}

/// The codecs a video transcode may make, best first as jellyfin-web
/// orders them for HLS in fMP4 (AV1, HEVC, H.264, VP9): the server takes
/// the first it may encode (`AllowHevcEncoding`, `AllowAv1Encoding`).
fn transcode_video_codecs(support: &MediaSupport) -> String {
    joined(&[
        ("av1", support.hls_av1),
        ("hevc", support.hevc),
        ("h264", support.h264),
        ("vp9", support.vp9),
    ])
}

/// `codecs` (comma separated) with `preferred` moved first, when it is
/// among them (jellyfin-web's `preferredTranscodeVideoCodec`).
fn preferred_first(codecs: &str, preferred: Option<&str>) -> String {
    let mut list: Vec<&str> = codecs
        .split(',')
        .filter(|codec| !codec.is_empty())
        .collect();
    if let Some(at) =
        preferred.and_then(|preferred| list.iter().position(|codec| *codec == preferred))
    {
        let codec = list.remove(at);
        list.insert(0, codec);
    }
    list.join(",")
}

/// `Width` at most `max_width`, if there is one.
fn width_limit(max_width: Option<u32>) -> Vec<ProfileCondition> {
    max_width
        .map(|width| ProfileCondition::optional("LessThanEqual", "Width", &width.to_string()))
        .into_iter()
        .collect()
}

/// The limits on what the browser decodes, and those the user set: the
/// channels of audio (alone or in video) and, when they ask, the width
/// of video played directly.
fn codec_profiles(support: &MediaSupport, limits: ProfileLimits) -> Vec<CodecProfile> {
    let mut profiles = vec![h264_limits()];
    if let Some(channels) = limits.audio_channels {
        for kind in ["Audio", "VideoAudio"] {
            profiles.push(CodecProfile {
                r#type: kind,
                codec: None,
                conditions: vec![ProfileCondition::optional(
                    "LessThanEqual",
                    "AudioChannels",
                    &channels.to_string(),
                )],
            });
        }
    }
    if limits.limit_direct_play && limits.max_width.is_some() {
        profiles.push(CodecProfile {
            r#type: "Video",
            codec: None,
            conditions: width_limit(limits.max_width),
        });
    }
    if !support.secondary_audio {
        // Only the first audio track plays: another one is transcoded.
        profiles.push(CodecProfile {
            r#type: "VideoAudio",
            codec: None,
            conditions: vec![ProfileCondition::optional(
                "Equals",
                "IsSecondaryAudio",
                "false",
            )],
        });
    }
    profiles
}

/// What browsers decode of H.264: no High 10 or 4:2:2, level 5.2 at most,
/// SDR, progressive.
fn h264_limits() -> CodecProfile {
    let condition = |condition, property, value: &str, is_required| ProfileCondition {
        condition,
        property,
        value: value.to_owned(),
        is_required,
    };
    CodecProfile {
        r#type: "Video",
        codec: Some("h264"),
        conditions: vec![
            condition(
                "EqualsAny",
                "VideoProfile",
                "high|main|baseline|constrained baseline",
                false,
            ),
            condition("LessThanEqual", "VideoLevel", "52", false),
            condition("EqualsAny", "VideoRangeType", "SDR", false),
            condition("NotEquals", "IsInterlaced", "true", false),
        ],
    }
}

/// The names whose flag is set, comma separated.
fn joined(names: &[(&str, bool)]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for (name, supported) in names {
        if *supported {
            kept.push(name);
        }
    }
    kept.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What headless Chrome 158 answers (no HEVC, AC-3 or E-AC-3).
    fn chrome() -> MediaSupport {
        MediaSupport {
            h264: true,
            av1: true,
            hls_av1: true,
            vp8: true,
            vp9: true,
            aac: true,
            mp3: true,
            opus: true,
            flac: true,
            vorbis: true,
            mkv: true,
            native_hls: true,
            mse_fmp4: true,
            text_subtitles: true,
            ..MediaSupport::default()
        }
    }

    #[test]
    fn user_limits_bound_channels_and_width() {
        let limits = ProfileLimits {
            audio_channels: Some(6),
            max_width: Some(1280),
            limit_direct_play: true,
            ..ProfileLimits::default()
        };
        let profile = DeviceProfile::for_browser(&chrome(), limits);
        assert!(
            profile
                .transcoding_profiles
                .iter()
                .all(|transcoding| transcoding.max_audio_channels == "6")
        );
        let video = profile
            .transcoding_profiles
            .iter()
            .find(|transcoding| transcoding.r#type == "Video")
            .expect("a video transcode");
        assert_eq!(video.conditions[0].property, "Width");
        assert_eq!(video.conditions[0].value, "1280");
        let limited: Vec<(&str, &str)> = profile
            .codec_profiles
            .iter()
            .filter(|codec| codec.codec.is_none())
            .flat_map(|codec| {
                codec
                    .conditions
                    .iter()
                    .map(move |condition| (codec.r#type, condition.property))
            })
            .collect();
        for expected in [
            ("Audio", "AudioChannels"),
            ("VideoAudio", "AudioChannels"),
            ("Video", "Width"),
        ] {
            assert!(limited.contains(&expected), "{expected:?}: {limited:?}");
        }
        let automatic = DeviceProfile::for_browser(&chrome(), ProfileLimits::default());
        assert!(
            automatic
                .transcoding_profiles
                .iter()
                .all(|transcoding| transcoding.max_audio_channels == "2"
                    && transcoding.conditions.is_empty())
        );
    }

    #[test]
    fn chrome_plays_its_codecs_and_takes_fmp4_hls() {
        let profile = DeviceProfile::for_browser(&chrome(), ProfileLimits::default());
        let mkv = profile
            .direct_play_profiles
            .iter()
            .find(|profile| profile.container == "mkv")
            .expect("Matroska plays");
        assert_eq!(mkv.video_codec.as_deref(), Some("h264,vp9,av1"));
        assert_eq!(mkv.audio_codec.as_deref(), Some("aac,mp3,opus,flac"));
        let video_hls = profile
            .transcoding_profiles
            .iter()
            .find(|profile| profile.r#type == "Video")
            .expect("video transcodes");
        assert_eq!((video_hls.container, video_hls.protocol), ("mp4", "hls"));
        assert_eq!(
            video_hls.video_codec.as_deref(),
            Some("av1,h264,vp9"),
            "jellyfin-web's order"
        );
        assert!(!video_hls.break_on_non_key_frames, "native HLS");
        let json = serde_json::to_value(&profile).expect("serializes");
        assert_eq!(json["SubtitleProfiles"][0]["Format"], "vtt");
        assert_eq!(
            json["SubtitleProfiles"].as_array().map(Vec::len),
            Some(1),
            "ASS is burned in unless our renderer draws it"
        );
        let rendering = DeviceProfile::for_browser(
            &MediaSupport {
                ass_subtitles: true,
                ..chrome()
            },
            ProfileLimits::default(),
        );
        let formats: Vec<&str> = rendering
            .subtitle_profiles
            .iter()
            .map(|profile| profile.format)
            .collect();
        assert_eq!(formats, ["vtt", "ass", "ssa"]);
        let burning_all = DeviceProfile::for_browser(
            &MediaSupport {
                text_subtitles: false,
                ..chrome()
            },
            ProfileLimits::default(),
        );
        assert!(
            burning_all.subtitle_profiles.is_empty(),
            "subtitleburnin all"
        );
        assert!(
            json["DirectPlayProfiles"][0].get("Type").is_some(),
            "{json}"
        );
    }

    #[test]
    fn without_hls_only_audio_transcodes_remain() {
        let support = MediaSupport {
            native_hls: false,
            mse_fmp4: false,
            ..chrome()
        };
        let profile = DeviceProfile::for_browser(&support, ProfileLimits::default());
        assert!(
            profile
                .transcoding_profiles
                .iter()
                .all(|profile| profile.protocol == "http"),
            "{:?}",
            profile.transcoding_profiles
        );
    }

    #[test]
    fn only_browsers_switching_audio_tracks_direct_play_a_second_one() {
        let secondary = |support: &MediaSupport| {
            DeviceProfile::for_browser(support, ProfileLimits::default())
                .codec_profiles
                .iter()
                .any(|profile| {
                    profile.r#type == "VideoAudio"
                        && profile.codec.is_none()
                        && profile.conditions[0].property == "IsSecondaryAudio"
                })
        };
        assert!(secondary(&chrome()));
        let safari = MediaSupport {
            secondary_audio: true,
            ..chrome()
        };
        assert!(!secondary(&safari));
    }

    #[test]
    fn the_preferred_codecs_come_first() {
        let limits = ProfileLimits {
            preferred_video_codec: Some("h264"),
            preferred_audio_codec: Some("opus"),
            ..ProfileLimits::default()
        };
        let profile = DeviceProfile::for_browser(&chrome(), limits);
        let video = profile
            .transcoding_profiles
            .iter()
            .find(|profile| profile.r#type == "Video")
            .expect("video transcodes");
        assert_eq!(video.video_codec.as_deref(), Some("h264,av1,vp9"));
        assert_eq!(video.audio_codec, "opus,aac,flac");
        let hevc = ProfileLimits {
            preferred_video_codec: Some("hevc"),
            ..ProfileLimits::default()
        };
        let profile = DeviceProfile::for_browser(&chrome(), hevc);
        let video = profile
            .transcoding_profiles
            .iter()
            .find(|profile| profile.r#type == "Video")
            .expect("video transcodes");
        assert_eq!(
            video.video_codec.as_deref(),
            Some("av1,h264,vp9"),
            "a codec the browser lacks changes nothing"
        );
        let phone = MediaSupport {
            hls_av1: false,
            ..chrome()
        };
        let profile = DeviceProfile::for_browser(&phone, ProfileLimits::default());
        let video = profile
            .transcoding_profiles
            .iter()
            .find(|profile| profile.r#type == "Video")
            .expect("video transcodes");
        assert_eq!(
            video.video_codec.as_deref(),
            Some("h264,vp9"),
            "no AV1 on phones"
        );
    }
}
