//! What the parts of a device profile match (`DirectPlayProfile`,
//! `CodecProfile`, `ContainerProfile`, `SubtitleProfile` methods), and the
//! profile's bitrate defaults.
//!
use crate::container_helper;
use crate::device_profile::CodecProfile;
use crate::device_profile::CodecType;
use crate::device_profile::ContainerProfile;
use crate::device_profile::DeviceProfile;
use crate::device_profile::DirectPlayProfile;
use crate::device_profile::ProfileType;
use crate::device_profile::SubtitleProfile;

/// `DeviceProfile`'s defaults for bitrates the client leaves out (8 Mbit/s,
/// and 128 kbit/s for transcoded music). A client sending `null` gets the
/// default too: the API's JSON reader cannot tell it from absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileBitrates {
    pub max_streaming: i32,
    pub max_static: i32,
    pub music_streaming_transcoding: i32,
    pub max_static_music: i32,
}

impl ProfileBitrates {
    /// The profile's bitrates, defaults filled in.
    #[must_use]
    pub fn of(profile: &DeviceProfile) -> Self {
        const DEFAULT: i32 = 8_000_000;
        Self {
            max_streaming: profile.max_streaming_bitrate.unwrap_or(DEFAULT),
            max_static: profile.max_static_bitrate.unwrap_or(DEFAULT),
            music_streaming_transcoding: profile
                .music_streaming_transcoding_bitrate
                .unwrap_or(128_000),
            max_static_music: profile.max_static_music_bitrate.unwrap_or(DEFAULT),
        }
    }
}

/// `DirectPlayProfile.SupportsContainer`.
#[must_use]
pub fn supports_container(profile: &DirectPlayProfile, container: Option<&str>) -> bool {
    container_helper::contains_container(Some(&profile.container), container)
}

/// `DirectPlayProfile.SupportsVideoCodec`: video profiles only.
#[must_use]
pub fn supports_video_codec(profile: &DirectPlayProfile, codec: Option<&str>) -> bool {
    profile.kind == ProfileType::Video
        && container_helper::contains_container(profile.video_codec.as_deref(), codec)
}

/// `DirectPlayProfile.SupportsAudioCodec`: audio profiles, and video
/// profiles (which restrict audio too).
#[must_use]
pub fn supports_audio_codec(profile: &DirectPlayProfile, codec: Option<&str>) -> bool {
    matches!(profile.kind, ProfileType::Audio | ProfileType::Video)
        && container_helper::contains_container(profile.audio_codec.as_deref(), codec)
}

/// The container a codec or container profile is checked against: for an
/// `hls` profile with `use_sub_container`, its sub-container.
fn profile_container<'a>(
    container: Option<&'a str>,
    sub_container: Option<&'a str>,
    use_sub_container: bool,
) -> Option<&'a str> {
    let is_hls = container.is_some_and(|container| container.eq_ignore_ascii_case("hls"));
    if use_sub_container && is_hls {
        sub_container
    } else {
        container
    }
}

/// `CodecProfile.ContainsAnyCodec(codec, container)`: the container
/// matches and the codec is listed (`-` not read as an exclusion). The
/// container goes through the `string` overload, so a source without one
/// matches only an exclusion list.
#[must_use]
pub fn codec_profile_applies(
    profile: &CodecProfile,
    codec: &str,
    container: Option<&str>,
    use_sub_container: bool,
) -> bool {
    let checked = profile_container(
        profile.container.as_deref(),
        profile.sub_container.as_deref(),
        use_sub_container,
    );
    container_helper::contains_container(checked, container)
        && container_helper::contains_listed(profile.codec.as_deref(), codec)
}

/// `CodecProfile.ContainsAnyCodec(IReadOnlyList<string> codecs, ...)`:
/// as [`codec_profile_applies`] for any of `codecs`.
#[must_use]
pub fn codec_profile_applies_to_any(
    profile: &CodecProfile,
    codecs: &[&str],
    container: Option<&str>,
    use_sub_container: bool,
) -> bool {
    let checked = profile_container(
        profile.container.as_deref(),
        profile.sub_container.as_deref(),
        use_sub_container,
    );
    container_helper::contains_container(checked, container)
        && codecs
            .iter()
            .any(|codec| container_helper::contains_listed(profile.codec.as_deref(), codec))
}

/// Whether the codec profile is of `kind`.
#[must_use]
pub fn is_codec_type(profile: &CodecProfile, kind: CodecType) -> bool {
    profile.kind == kind
}

/// `ContainerProfile.ContainsContainer`.
#[must_use]
pub fn container_profile_applies(
    profile: &ContainerProfile,
    container: &str,
    use_sub_container: bool,
) -> bool {
    let checked = profile_container(
        profile.container.as_deref(),
        profile.sub_container.as_deref(),
        use_sub_container,
    );
    container_helper::contains_container_or_empty(checked, container)
}

/// `SubtitleProfile.SupportsLanguage`: any language without a list; an
/// unknown language is `und`.
#[must_use]
pub fn supports_language(profile: &SubtitleProfile, language: Option<&str>) -> bool {
    let Some(languages) = profile.language.as_deref().filter(|list| !list.is_empty()) else {
        return true;
    };
    let language = language
        .filter(|language| !language.is_empty())
        .unwrap_or("und");
    container_helper::contains_container(Some(languages), Some(language))
}

#[cfg(test)]
mod tests {
    use crate::device_profile::CodecProfile;
    use crate::device_profile::CodecType;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::ProfileType;
    use crate::device_profile::SubtitleDeliveryMethod;
    use crate::device_profile::SubtitleProfile;

    use super::ProfileBitrates;
    use super::codec_profile_applies;
    use super::codec_profile_applies_to_any;
    use super::supports_audio_codec;
    use super::supports_container;
    use super::supports_language;
    use super::supports_video_codec;

    #[test]
    fn direct_play_profiles() {
        let video = DirectPlayProfile {
            container: "mp4,mkv".to_owned(),
            video_codec: Some("h264,hevc".to_owned()),
            audio_codec: Some("aac".to_owned()),
            kind: ProfileType::Video,
        };
        assert!(supports_container(&video, Some("matroska,webm,mkv")));
        assert!(!supports_container(&video, None));
        assert!(supports_video_codec(&video, Some("HEVC")));
        assert!(supports_audio_codec(&video, Some("aac")));
        assert!(!supports_audio_codec(&video, Some("dts")));
        let audio = DirectPlayProfile {
            container: "flac".to_owned(),
            audio_codec: None,
            video_codec: None,
            kind: ProfileType::Audio,
        };
        assert!(
            !supports_video_codec(&audio, Some("h264")),
            "audio profiles carry no video"
        );
        assert!(
            supports_audio_codec(&audio, Some("flac")),
            "no list: any codec"
        );
        assert!(
            !supports_audio_codec(&audio, None),
            "but not an unknown one"
        );
        let photo = DirectPlayProfile {
            container: String::new(),
            audio_codec: None,
            video_codec: None,
            kind: ProfileType::Photo,
        };
        assert!(!supports_audio_codec(&photo, Some("aac")));
    }

    #[test]
    fn codec_profiles() {
        let hls = CodecProfile {
            kind: CodecType::Video,
            codec: Some("h264".to_owned()),
            container: Some("hls".to_owned()),
            sub_container: Some("ts".to_owned()),
            conditions: Vec::new(),
            apply_conditions: Vec::new(),
        };
        assert!(codec_profile_applies(&hls, "h264", Some("hls"), false));
        assert!(
            codec_profile_applies(&hls, "h264", Some("ts"), true),
            "the sub-container"
        );
        assert!(!codec_profile_applies(&hls, "h264", Some("mp4"), true));
        assert!(!codec_profile_applies(&hls, "hevc", Some("hls"), false));
        let any = CodecProfile {
            kind: CodecType::VideoAudio,
            codec: Some("-aac".to_owned()),
            container: None,
            sub_container: None,
            conditions: Vec::new(),
            apply_conditions: Vec::new(),
        };
        assert!(
            codec_profile_applies(&any, "-aac", Some("mkv"), false),
            "`-` is part of the name"
        );
        assert!(!codec_profile_applies(&any, "aac", Some("mkv"), false));
        assert!(
            !codec_profile_applies(&any, "-aac", None, false),
            "no container matches only an exclusion list"
        );
        let excluding = CodecProfile {
            container: Some("-mp4".to_owned()),
            ..any
        };
        assert!(codec_profile_applies(&excluding, "-aac", Some(""), false));
        assert!(codec_profile_applies_to_any(
            &hls,
            &["hevc", "h264"],
            Some("hls"),
            false
        ));
    }

    #[test]
    fn subtitle_languages_and_bitrates() {
        let subtitles = |language: Option<&str>| SubtitleProfile {
            format: Some("srt".to_owned()),
            method: SubtitleDeliveryMethod::External,
            didl_mode: None,
            language: language.map(str::to_owned),
            container: None,
        };
        let listed = subtitles(Some("eng,und"));
        assert!(supports_language(&listed, None), "unknown is und");
        assert!(supports_language(&listed, Some("ENG")));
        assert!(!supports_language(&listed, Some("fre")));
        assert!(supports_language(&subtitles(None), Some("fre")));
        let bitrates = ProfileBitrates::of(&DeviceProfile {
            max_streaming_bitrate: Some(120_000_000),
            ..DeviceProfile::default()
        });
        assert_eq!(bitrates.max_streaming, 120_000_000);
        assert_eq!(bitrates.max_static, 8_000_000);
        assert_eq!(bitrates.music_streaming_transcoding, 128_000);
    }
}
