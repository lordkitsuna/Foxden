//! How a subtitle stream reaches the client (`StreamBuilder`'s
//! `GetSubtitleProfile` and `GetDefaultSubtitleStreamIndex`).

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

use crate::container_helper;
use crate::device_profile::StreamProtocol;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::device_profile::SubtitleProfile;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::profile_matching;
use crate::subtitle_format;

/// Where the subtitle stream is going: the play method, and for a
/// transcode the output container and sub protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleTarget<'a> {
    pub play_method: PlayMethod,
    pub container: Option<&'a str>,
    pub sub_protocol: Option<StreamProtocol>,
}

/// `GetSubtitleProfile`: an embed profile for the format (or one it
/// converts to) when the stream stays in the file, else an external or
/// HLS profile without and then with conversion, else burning in
/// (`Encode`). The extractor and converter are taken to handle every
/// format, as Jellyfin's are.
#[must_use]
pub fn subtitle_profile(
    source: &MediaSource,
    stream: &MediaStream,
    profiles: &[SubtitleProfile],
    target: SubtitleTarget<'_>,
) -> SubtitleProfile {
    let into_hls = target.play_method == PlayMethod::Transcode
        && target.sub_protocol == Some(StreamProtocol::Hls);
    if !stream.is_external && !into_hls {
        let embeddable: Vec<&SubtitleProfile> = profiles
            .iter()
            .filter(|profile| embeds(profile, stream, target))
            .collect();
        let is_text = subtitle_format::is_text_subtitle_stream(stream);
        let same_format = embeddable.iter().find(|profile| {
            is_text == subtitle_format::is_text_format(profile.format.as_deref())
                && same_codec(profile.format.as_deref(), stream.codec.as_deref())
        });
        let converted = || {
            embeddable.iter().find(|profile| {
                subtitle_format::supports_conversion_to(stream, profile.format.as_deref())
            })
        };
        if let Some(profile) = same_format.or_else(converted) {
            return (*profile).clone();
        }
    }
    external_profile(source, stream, profiles, target.play_method, false)
        .or_else(|| external_profile(source, stream, profiles, target.play_method, true))
        .cloned()
        .unwrap_or_else(|| SubtitleProfile {
            format: stream.codec.clone(),
            method: SubtitleDeliveryMethod::Encode,
            didl_mode: None,
            language: None,
            container: None,
        })
}

/// Whether `profile` embeds the stream's language in the target
/// container.
fn embeds(profile: &SubtitleProfile, stream: &MediaStream, target: SubtitleTarget<'_>) -> bool {
    profile_matching::supports_language(profile, stream.language.as_deref())
        && profile.method == SubtitleDeliveryMethod::Embed
        && container_helper::contains_container(profile.container.as_deref(), target.container)
        && (target.play_method != PlayMethod::Transcode || embeds_in(target.container))
}

/// `IsSubtitleEmbedSupported`: a transcode embeds subtitles in Matroska,
/// not in MPEG-TS or MP4.
fn embeds_in(container: Option<&str>) -> bool {
    let Some(container) = container.filter(|container| !container.is_empty()) else {
        return false;
    };
    !container_helper::contains_container(Some(container), Some("ts,mpegts,mp4"))
        && container_helper::contains_container(Some(container), Some("mkv,matroska"))
}

/// `string.Equals(a, b, OrdinalIgnoreCase)` for optional text.
fn same_codec(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        (None, None) => true,
        _ => false,
    }
}

/// `GetExternalSubtitleProfile`: an external profile of the stream's kind
/// (text or picture), or an HLS profile for text when transcoding; one
/// that needs conversion only with `allow_conversion` (text that converts,
/// not from an endless stream).
fn external_profile<'p>(
    source: &MediaSource,
    stream: &MediaStream,
    profiles: &'p [SubtitleProfile],
    play_method: PlayMethod,
    allow_conversion: bool,
) -> Option<&'p SubtitleProfile> {
    let is_text = subtitle_format::is_text_subtitle_stream(stream);
    profiles.iter().find(|profile| {
        let matches_kind = match profile.method {
            SubtitleDeliveryMethod::External => {
                is_text == subtitle_format::is_text_format(profile.format.as_deref())
            }
            SubtitleDeliveryMethod::Hls => play_method == PlayMethod::Transcode && is_text,
            _ => false,
        };
        if !matches_kind
            || !profile_matching::supports_language(profile, stream.language.as_deref())
        {
            return false;
        }
        if same_codec(stream.codec.as_deref(), profile.format.as_deref()) {
            return true;
        }
        allow_conversion
            && !source.is_infinite_stream
            && subtitle_format::supports_conversion_to(stream, profile.format.as_deref())
    })
}

/// `GetDefaultSubtitleStreamIndex`: among the best-scored subtitle
/// streams, the first with an external profile for its format when
/// several tie; else the source's default.
#[must_use]
pub fn default_subtitle_stream_index(
    source: &MediaSource,
    profiles: &[SubtitleProfile],
) -> Option<i32> {
    let scored = || {
        source
            .streams
            .iter()
            .filter(|stream| stream.kind == MediaStreamType::Subtitle)
            .filter_map(|stream| {
                let score = source.subtitle_scores.get(&stream.index)?;
                Some((stream, *score))
            })
    };
    let best = scored().map(|(_, score)| score).fold(-1, i32::max);
    let top: Vec<&MediaStream> = scored()
        .filter(|(_, score)| *score == best)
        .map(|(stream, _)| stream)
        .collect();
    if top.len() > 1 {
        let external = top.iter().find(|stream| {
            profiles.iter().any(|profile| {
                profile.method == SubtitleDeliveryMethod::External
                    && same_codec(profile.format.as_deref(), stream.codec.as_deref())
            })
        });
        if let Some(stream) = external {
            return Some(stream.index);
        }
    }
    source.default_subtitle_stream_index
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::SubtitleTarget;
    use crate::device_profile::StreamProtocol;
    use crate::device_profile::SubtitleDeliveryMethod as Method;
    use crate::device_profile::SubtitleProfile;
    use crate::media_source::MediaSource;
    use crate::play_method::PlayMethod;

    fn profile(format: &str, method: Method) -> SubtitleProfile {
        SubtitleProfile {
            format: Some(format.to_owned()),
            method,
            didl_mode: None,
            language: None,
            container: None,
        }
    }

    fn subtitle(index: i32, codec: &str) -> MediaStream {
        let mut stream = MediaStream::new(index, MediaStreamType::Subtitle);
        stream.codec = Some(codec.to_owned());
        stream.language = Some("eng".to_owned());
        stream
    }

    const DIRECT: SubtitleTarget<'static> = SubtitleTarget {
        play_method: PlayMethod::DirectPlay,
        container: Some("mkv"),
        sub_protocol: None,
    };

    const HLS: SubtitleTarget<'static> = SubtitleTarget {
        play_method: PlayMethod::Transcode,
        container: Some("ts"),
        sub_protocol: Some(StreamProtocol::Hls),
    };

    fn chosen(
        stream: &MediaStream,
        profiles: &[SubtitleProfile],
        target: SubtitleTarget<'_>,
    ) -> (Method, Option<String>) {
        let source = MediaSource::new("a".to_owned());
        let profile = super::subtitle_profile(&source, stream, profiles, target);
        (profile.method, profile.format)
    }

    fn pick(method: Method, format: &str) -> (Method, Option<String>) {
        (method, Some(format.to_owned()))
    }

    #[test]
    fn embedded() {
        let ass = [profile("ass", Method::Embed)];
        assert_eq!(
            chosen(&subtitle(2, "ASS"), &ass, DIRECT),
            pick(Method::Embed, "ass")
        );
        let profiles = [
            profile("ass", Method::Embed),
            profile("SRT", Method::Embed),
            profile("vtt", Method::External),
        ];
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, DIRECT),
            pick(Method::Embed, "SRT")
        );
        assert_eq!(
            chosen(&subtitle(2, "subrip"), &profiles, DIRECT),
            pick(Method::Embed, "SRT"),
            "converted"
        );
        assert_eq!(
            chosen(&subtitle(2, "ssa"), &profiles, DIRECT),
            pick(Method::Encode, "ssa")
        );
        let mut french = subtitle(2, "srt");
        french.language = Some("fre".to_owned());
        let mut english_only = profiles.clone();
        english_only[1].language = Some("eng".to_owned());
        assert_eq!(
            chosen(&french, &english_only, DIRECT),
            pick(Method::External, "vtt"),
            "not to ASS; the language rules out SRT"
        );
        let mut mp4_only = profiles.clone();
        mp4_only[0].container = Some("mp4".to_owned());
        mp4_only[1].container = Some("mp4".to_owned());
        assert_eq!(
            chosen(&subtitle(2, "srt"), &mp4_only, DIRECT),
            pick(Method::External, "vtt")
        );
        let mut external = subtitle(2, "srt");
        external.is_external = true;
        assert_eq!(
            chosen(&external, &profiles, DIRECT),
            pick(Method::External, "vtt")
        );
    }

    #[test]
    fn transcodes_embed_only_in_matroska() {
        let profiles = [profile("srt", Method::Embed)];
        let into = |container| SubtitleTarget {
            play_method: PlayMethod::Transcode,
            container: Some(container),
            sub_protocol: Some(StreamProtocol::Http),
        };
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, into("mkv")),
            pick(Method::Embed, "srt")
        );
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, into("matroska")),
            pick(Method::Embed, "srt")
        );
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, into("mp4")),
            pick(Method::Encode, "srt")
        );
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, into("mkv,ts")),
            pick(Method::Encode, "srt")
        );
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, into("webm")),
            pick(Method::Encode, "srt")
        );
        let no_container = SubtitleTarget {
            container: None,
            ..into("mkv")
        };
        let any_container = [SubtitleProfile {
            container: Some("-mp4".to_owned()),
            ..profile("srt", Method::Embed)
        }];
        assert_eq!(
            chosen(&subtitle(2, "srt"), &any_container, no_container),
            pick(Method::Encode, "srt")
        );
        let direct_no_container = SubtitleTarget {
            play_method: PlayMethod::DirectPlay,
            ..no_container
        };
        assert_eq!(
            chosen(&subtitle(2, "srt"), &any_container, direct_no_container),
            pick(Method::Embed, "srt")
        );
    }

    #[test]
    fn external_and_hls() {
        let profiles = [
            profile("vtt", Method::Hls),
            profile("srt", Method::External),
            profile("pgssub", Method::External),
        ];
        assert_eq!(
            chosen(&subtitle(2, "srt"), &profiles, HLS),
            pick(Method::External, "srt"),
            "no conversion first"
        );
        assert_eq!(
            chosen(&subtitle(2, "subrip"), &profiles, HLS),
            pick(Method::Hls, "vtt")
        );
        assert_eq!(
            chosen(&subtitle(2, "subrip"), &profiles, DIRECT),
            pick(Method::External, "srt"),
            "HLS only when transcoding"
        );
        assert_eq!(
            chosen(&subtitle(2, "pgssub"), &profiles, HLS),
            pick(Method::External, "pgssub")
        );
        assert_eq!(
            chosen(&subtitle(2, "dvdsub"), &profiles, HLS),
            pick(Method::Encode, "dvdsub"),
            "pictures do not convert"
        );
        assert_eq!(
            chosen(&subtitle(2, "ass"), &profiles, HLS),
            pick(Method::Encode, "ass")
        );
        let mut live = MediaSource::new("a".to_owned());
        live.is_infinite_stream = true;
        let live_choice = super::subtitle_profile(&live, &subtitle(2, "subrip"), &profiles, HLS);
        assert_eq!(
            live_choice.method,
            Method::Encode,
            "no conversion of endless streams"
        );
        let mut french = profiles;
        for profile in &mut french {
            profile.language = Some("fre".to_owned());
        }
        assert_eq!(
            chosen(&subtitle(2, "srt"), &french, HLS),
            pick(Method::Encode, "srt")
        );
        let drop = [profile("srt", Method::Drop)];
        assert_eq!(
            chosen(&subtitle(2, "srt"), &drop, HLS),
            pick(Method::Encode, "srt")
        );
    }

    #[test]
    fn default_index() {
        let mut source = MediaSource::new("a".to_owned());
        source.streams = vec![
            subtitle(2, "ass"),
            subtitle(3, "srt"),
            subtitle(4, "vtt"),
            MediaStream::new(5, MediaStreamType::Audio),
        ];
        source.default_subtitle_stream_index = Some(2);
        let profiles = [
            profile("ass", Method::Embed),
            profile("srt", Method::External),
        ];
        assert_eq!(
            super::default_subtitle_stream_index(&source, &profiles),
            Some(2),
            "no scores"
        );
        source
            .subtitle_scores
            .extend([(2, 5), (3, 5), (4, 1), (5, 9)]);
        assert_eq!(
            super::default_subtitle_stream_index(&source, &profiles),
            Some(3),
            "the external format among the best"
        );
        source.subtitle_scores.insert(3, 6);
        source.default_subtitle_stream_index = Some(4);
        assert_eq!(
            super::default_subtitle_stream_index(&source, &profiles),
            Some(4),
            "one best keeps the default"
        );
        source.subtitle_scores = [(2, -3), (3, -3)].into_iter().collect();
        assert_eq!(
            super::default_subtitle_stream_index(&source, &profiles),
            Some(4),
            "scores below -1 never win"
        );
        source.subtitle_scores = [(2, -1), (3, -1)].into_iter().collect();
        assert_eq!(
            super::default_subtitle_stream_index(&source, &profiles),
            Some(3)
        );
        for stream in &mut source.streams {
            stream.codec = None;
        }
        let unnamed = [SubtitleProfile {
            format: None,
            ..profile("", Method::External)
        }];
        assert_eq!(
            super::default_subtitle_stream_index(&source, &unnamed),
            Some(2),
            "no format matches no codec"
        );
    }

    #[test]
    fn unknown_codecs() {
        let mut unknown = subtitle(2, "");
        unknown.codec = None;
        let unnamed = [SubtitleProfile {
            format: None,
            ..profile("", Method::Embed)
        }];
        assert_eq!(
            chosen(&unknown, &unnamed, DIRECT),
            (Method::Encode, None),
            "not text, not a picture"
        );
        let pictures = [profile("pgssub", Method::Hls)];
        assert_eq!(
            chosen(&subtitle(2, "pgssub"), &pictures, HLS),
            pick(Method::Encode, "pgssub"),
            "HLS takes text only"
        );
    }
}
