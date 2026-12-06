//! `ConditionProcessor`: whether a stream meets a device profile's
//! conditions (`Width LessThanEqual 1920`, `VideoProfile EqualsAny
//! high|main`, ...).
//!
//! An unknown value meets a condition unless it is required. Numbers and
//! enum values parse as .NET does (enum values by name, ignoring case, or
//! by number); a condition whose value does not parse is not met. A
//! comparison a type has no meaning for (`LessThanEqual` on a string), an
//! audio condition on an unexpected property and a transport stream
//! timestamp that does not parse are Jellyfin exceptions: errors here.

use jf_core::TransportStreamTimestamp;
use jf_core::dotnet_text;
use thiserror::Error;

use crate::device_profile::ConditionProperty;
use crate::device_profile::ConditionType;
use crate::device_profile::ProfileCondition;
use crate::device_profile::VideoRangeType;

/// A condition Jellyfin cannot evaluate (it throws).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConditionError {
    /// The comparison does not apply to the property's type.
    #[error("unexpected condition {0:?} for {1:?}")]
    Comparison(ConditionType, ConditionProperty),
    /// An audio or image condition on another property.
    #[error("unexpected condition on {0:?}")]
    Property(ConditionProperty),
    /// A timestamp condition whose value names no timestamp kind.
    #[error("invalid transport stream timestamp {0:?}")]
    Timestamp(String),
}

/// What a video stream's conditions are checked against
/// (`IsVideoConditionSatisfied`'s arguments).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoFacts {
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub bit_depth: Option<i32>,
    pub bitrate: Option<i32>,
    pub profile: Option<String>,
    pub range_type: Option<VideoRangeType>,
    pub level: Option<f64>,
    pub framerate: Option<f32>,
    pub packet_length: Option<i32>,
    pub timestamp: Option<TransportStreamTimestamp>,
    pub is_anamorphic: Option<bool>,
    pub is_interlaced: Option<bool>,
    pub ref_frames: Option<i32>,
    pub num_streams: i32,
    pub num_video_streams: Option<i32>,
    pub num_audio_streams: Option<i32>,
    pub codec_tag: Option<String>,
    pub is_avc: Option<bool>,
}

/// What an audio stream's conditions are checked against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioFacts {
    pub channels: Option<i32>,
    pub bitrate: Option<i32>,
    pub sample_rate: Option<i32>,
    pub bit_depth: Option<i32>,
    /// Only for audio in a video file.
    pub profile: Option<String>,
    /// Only for audio in a video file.
    pub is_secondary: Option<bool>,
}

/// `IsVideoConditionSatisfied`; conditions on other properties are met.
///
/// # Errors
/// The comparison does not apply to the property, or a timestamp value is
/// invalid.
pub fn video_condition(
    condition: &ProfileCondition,
    facts: &VideoFacts,
) -> Result<bool, ConditionError> {
    use ConditionProperty as Property;
    match condition.property {
        Property::IsInterlaced => bool_condition(condition, facts.is_interlaced),
        Property::IsAnamorphic => bool_condition(condition, facts.is_anamorphic),
        Property::IsAvc => bool_condition(condition, facts.is_avc),
        Property::VideoFramerate => double_condition(condition, facts.framerate.map(f64::from)),
        Property::VideoLevel => double_condition(condition, facts.level),
        Property::VideoProfile => string_condition(condition, facts.profile.as_deref()),
        Property::VideoRangeType => range_condition(condition, facts.range_type),
        Property::VideoCodecTag => string_condition(condition, facts.codec_tag.as_deref()),
        Property::PacketLength => int_condition(condition, facts.packet_length),
        Property::VideoBitDepth => int_condition(condition, facts.bit_depth),
        Property::VideoBitrate => int_condition(condition, facts.bitrate),
        Property::Height => int_condition(condition, facts.height),
        Property::Width => int_condition(condition, facts.width),
        Property::RefFrames => int_condition(condition, facts.ref_frames),
        Property::NumStreams => int_condition(condition, Some(facts.num_streams)),
        Property::NumAudioStreams => int_condition(condition, facts.num_audio_streams),
        Property::NumVideoStreams => int_condition(condition, facts.num_video_streams),
        Property::VideoTimestamp => timestamp_condition(condition, facts.timestamp),
        _ => Ok(true),
    }
}

/// `IsImageConditionSatisfied`.
///
/// # Errors
/// A condition on anything but the width or height, or a comparison that
/// does not apply.
pub fn image_condition(
    condition: &ProfileCondition,
    width: Option<i32>,
    height: Option<i32>,
) -> Result<bool, ConditionError> {
    match condition.property {
        ConditionProperty::Height => int_condition(condition, height),
        ConditionProperty::Width => int_condition(condition, width),
        other => Err(ConditionError::Property(other)),
    }
}

/// `IsAudioConditionSatisfied` (audio files: no profile or secondary
/// track).
///
/// # Errors
/// A condition on another property, or a comparison that does not apply.
pub fn audio_condition(
    condition: &ProfileCondition,
    facts: &AudioFacts,
) -> Result<bool, ConditionError> {
    match condition.property {
        ConditionProperty::AudioBitrate => int_condition(condition, facts.bitrate),
        ConditionProperty::AudioChannels => int_condition(condition, facts.channels),
        ConditionProperty::AudioSampleRate => int_condition(condition, facts.sample_rate),
        ConditionProperty::AudioBitDepth => int_condition(condition, facts.bit_depth),
        other => Err(ConditionError::Property(other)),
    }
}

/// `IsVideoAudioConditionSatisfied` (audio in a video file).
///
/// # Errors
/// A condition on another property, or a comparison that does not apply.
pub fn video_audio_condition(
    condition: &ProfileCondition,
    facts: &AudioFacts,
) -> Result<bool, ConditionError> {
    match condition.property {
        ConditionProperty::AudioProfile => string_condition(condition, facts.profile.as_deref()),
        ConditionProperty::IsSecondaryAudio => bool_condition(condition, facts.is_secondary),
        _ => audio_condition(condition, facts),
    }
}

fn value(condition: &ProfileCondition) -> &str {
    &condition.value
}

fn comparison_error(condition: &ProfileCondition) -> ConditionError {
    ConditionError::Comparison(condition.condition, condition.property)
}

fn int_condition(
    condition: &ProfileCondition,
    current: Option<i32>,
) -> Result<bool, ConditionError> {
    let Some(current) = current else {
        return Ok(!condition.is_required);
    };
    if condition.condition == ConditionType::EqualsAny {
        let listed = value(condition)
            .split('|')
            .any(|entry| dotnet_text::parse_int(entry) == Some(current));
        return Ok(listed);
    }
    let Some(expected) = dotnet_text::parse_int(value(condition)) else {
        return Ok(false);
    };
    Ok(match condition.condition {
        ConditionType::Equals => current == expected,
        ConditionType::GreaterThanEqual => current >= expected,
        ConditionType::LessThanEqual => current <= expected,
        ConditionType::NotEquals => current != expected,
        ConditionType::EqualsAny => unreachable!("handled above"),
    })
}

fn double_condition(
    condition: &ProfileCondition,
    current: Option<f64>,
) -> Result<bool, ConditionError> {
    let Some(current) = current else {
        return Ok(!condition.is_required);
    };
    if condition.condition == ConditionType::EqualsAny {
        let listed = value(condition)
            .split('|')
            .any(|entry| dotnet_text::parse_double(entry).is_some_and(|entry| entry.eq(&current)));
        return Ok(listed);
    }
    let Some(expected) = dotnet_text::parse_double(value(condition)) else {
        return Ok(false);
    };
    Ok(match condition.condition {
        ConditionType::Equals => current.eq(&expected),
        ConditionType::GreaterThanEqual => current >= expected,
        ConditionType::LessThanEqual => current <= expected,
        ConditionType::NotEquals => !current.eq(&expected),
        ConditionType::EqualsAny => unreachable!("handled above"),
    })
}

fn string_condition(
    condition: &ProfileCondition,
    current: Option<&str>,
) -> Result<bool, ConditionError> {
    let Some(current) = current.filter(|current| !current.is_empty()) else {
        return Ok(!condition.is_required);
    };
    let expected = value(condition);
    match condition.condition {
        ConditionType::EqualsAny => Ok(expected
            .split('|')
            .any(|entry| entry.eq_ignore_ascii_case(current))),
        ConditionType::Equals => Ok(current.eq_ignore_ascii_case(expected)),
        ConditionType::NotEquals => Ok(!current.eq_ignore_ascii_case(expected)),
        _ => Err(comparison_error(condition)),
    }
}

fn bool_condition(
    condition: &ProfileCondition,
    current: Option<bool>,
) -> Result<bool, ConditionError> {
    let Some(current) = current else {
        return Ok(!condition.is_required);
    };
    let Some(expected) = dotnet_text::parse_bool(value(condition)) else {
        return Ok(false);
    };
    match condition.condition {
        ConditionType::Equals => Ok(current == expected),
        ConditionType::NotEquals => Ok(current != expected),
        _ => Err(comparison_error(condition)),
    }
}

/// An enum value as `Enum.TryParse(text, ignoreCase: true)` reads it: a
/// name, or a number (one with no name equals nothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnumText<T> {
    Named(T),
    Unnamed,
}

fn parse_enum<T: Copy>(
    text: &str,
    order: &[T],
    name: impl Fn(T) -> &'static str,
) -> Option<EnumText<T>> {
    let trimmed = text.trim();
    if let Some(number) = dotnet_text::parse_long(trimmed) {
        let named = usize::try_from(number)
            .ok()
            .and_then(|index| order.get(index));
        return Some(named.map_or(EnumText::Unnamed, |value| EnumText::Named(*value)));
    }
    order
        .iter()
        .copied()
        .find(|value| name(*value).eq_ignore_ascii_case(trimmed))
        .map(EnumText::Named)
}

/// The range type; HDR10+ also meets a condition HDR10 meets.
fn range_condition(
    condition: &ProfileCondition,
    current: Option<VideoRangeType>,
) -> Result<bool, ConditionError> {
    let Some(current) = current.filter(|current| *current != VideoRangeType::Unknown) else {
        return Ok(!condition.is_required);
    };
    if current == VideoRangeType::Hdr10Plus
        && range_condition(condition, Some(VideoRangeType::Hdr10))?
    {
        return Ok(true);
    }
    let is = |text: &str| {
        parse_enum(text, VideoRangeType::ALL, VideoRangeType::as_str)
            == Some(EnumText::Named(current))
    };
    if condition.condition == ConditionType::EqualsAny {
        return Ok(value(condition).split('|').any(is));
    }
    let Some(expected) = parse_enum(
        value(condition),
        VideoRangeType::ALL,
        VideoRangeType::as_str,
    ) else {
        return Ok(false);
    };
    let equal = expected == EnumText::Named(current);
    match condition.condition {
        ConditionType::Equals => Ok(equal),
        ConditionType::NotEquals => Ok(!equal),
        _ => Err(comparison_error(condition)),
    }
}

fn timestamp_condition(
    condition: &ProfileCondition,
    current: Option<TransportStreamTimestamp>,
) -> Result<bool, ConditionError> {
    let Some(current) = current else {
        return Ok(!condition.is_required);
    };
    // `Enum.Parse` throws where `TryParse` would fail.
    let expected = parse_enum(
        value(condition),
        TransportStreamTimestamp::ALL,
        TransportStreamTimestamp::as_str,
    )
    .ok_or_else(|| ConditionError::Timestamp(value(condition).to_owned()))?;
    let equal = expected == EnumText::Named(current);
    match condition.condition {
        ConditionType::Equals => Ok(equal),
        ConditionType::NotEquals => Ok(!equal),
        _ => Err(comparison_error(condition)),
    }
}

#[cfg(test)]
mod tests {
    use jf_core::TransportStreamTimestamp;

    use crate::device_profile::ConditionProperty as Property;
    use crate::device_profile::ConditionType as Type;
    use crate::device_profile::ProfileCondition;
    use crate::device_profile::VideoRangeType;

    use super::AudioFacts;
    use super::ConditionError;
    use super::VideoFacts;
    use super::audio_condition;
    use super::image_condition;
    use super::video_audio_condition;
    use super::video_condition;

    fn condition(kind: Type, property: Property, value: &str, required: bool) -> ProfileCondition {
        ProfileCondition {
            condition: kind,
            property,
            value: value.to_owned(),
            is_required: required,
        }
    }

    fn video(
        kind: Type,
        property: Property,
        value: &str,
        facts: &VideoFacts,
    ) -> Result<bool, ConditionError> {
        video_condition(&condition(kind, property, value, true), facts)
    }

    #[test]
    fn unknown_values_meet_only_optional_conditions() {
        let facts = VideoFacts::default();
        let width = |required| condition(Type::LessThanEqual, Property::Width, "1920", required);
        assert_eq!(video_condition(&width(true), &facts), Ok(false));
        assert_eq!(video_condition(&width(false), &facts), Ok(true));
        let profile = condition(Type::Equals, Property::VideoProfile, "high", false);
        let empty = VideoFacts {
            profile: Some(String::new()),
            ..VideoFacts::default()
        };
        assert_eq!(
            video_condition(&profile, &empty),
            Ok(true),
            "empty text is unknown"
        );
        let range = condition(Type::Equals, Property::VideoRangeType, "SDR", true);
        let unknown = VideoFacts {
            range_type: Some(VideoRangeType::Unknown),
            ..VideoFacts::default()
        };
        assert_eq!(
            video_condition(&range, &unknown),
            Ok(false),
            "Unknown counts as unknown"
        );
    }

    #[test]
    fn numbers() {
        let facts = VideoFacts {
            width: Some(1920),
            level: Some(51.0),
            framerate: Some(23.976),
            num_streams: 3,
            ..VideoFacts::default()
        };
        assert_eq!(
            video(Type::LessThanEqual, Property::Width, " 1920 ", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::GreaterThanEqual, Property::Width, "1921", &facts),
            Ok(false)
        );
        assert_eq!(
            video(Type::NotEquals, Property::Width, "1280", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::EqualsAny, Property::Width, "1280|1920", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::Equals, Property::Width, "wide", &facts),
            Ok(false),
            "unparsable"
        );
        assert_eq!(
            video(Type::LessThanEqual, Property::VideoLevel, "52", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::Equals, Property::VideoLevel, "5.1e1", &facts),
            Ok(true)
        );
        assert_eq!(
            video(
                Type::LessThanEqual,
                Property::VideoFramerate,
                "1,000",
                &facts
            ),
            Ok(true)
        );
        assert_eq!(
            video(Type::EqualsAny, Property::VideoLevel, "41|51", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::LessThanEqual, Property::NumStreams, "2", &facts),
            Ok(false)
        );
        assert_eq!(
            video(Type::Equals, Property::Has64BitOffsets, "x", &facts),
            Ok(true),
            "ignored"
        );
    }

    #[test]
    fn text_and_flags() {
        let facts = VideoFacts {
            profile: Some("High".to_owned()),
            is_avc: Some(true),
            ..VideoFacts::default()
        };
        assert_eq!(
            video(Type::EqualsAny, Property::VideoProfile, "main|high", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::NotEquals, Property::VideoProfile, "HIGH", &facts),
            Ok(false)
        );
        assert_eq!(
            video(Type::LessThanEqual, Property::VideoProfile, "high", &facts),
            Err(ConditionError::Comparison(
                Type::LessThanEqual,
                Property::VideoProfile
            ))
        );
        assert_eq!(
            video(Type::Equals, Property::IsAvc, " TRUE ", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::NotEquals, Property::IsAvc, "true", &facts),
            Ok(false)
        );
        assert_eq!(
            video(Type::Equals, Property::IsAvc, "yes", &facts),
            Ok(false),
            "unparsable"
        );
        assert!(video(Type::EqualsAny, Property::IsAvc, "true", &facts).is_err());
    }

    #[test]
    fn range_types() {
        let range = |range| VideoFacts {
            range_type: Some(range),
            ..VideoFacts::default()
        };
        let plus = range(VideoRangeType::Hdr10Plus);
        assert_eq!(
            video(
                Type::EqualsAny,
                Property::VideoRangeType,
                "SDR|HDR10",
                &plus
            ),
            Ok(true),
            "HDR10+ is HDR10"
        );
        assert_eq!(
            video(
                Type::NotEquals,
                Property::VideoRangeType,
                "HDR10Plus",
                &plus
            ),
            Ok(true),
            "as HDR10"
        );
        let dovi = range(VideoRangeType::DoviWithHdr10);
        assert_eq!(
            video(
                Type::Equals,
                Property::VideoRangeType,
                "doviwithhdr10",
                &dovi
            ),
            Ok(true)
        );
        assert_eq!(
            video(Type::Equals, Property::VideoRangeType, "5", &dovi),
            Ok(true),
            "by number"
        );
        assert_eq!(
            video(Type::NotEquals, Property::VideoRangeType, "99", &dovi),
            Ok(true),
            "a number with no name"
        );
        assert_eq!(
            video(Type::EqualsAny, Property::VideoRangeType, "SDR|HLG", &dovi),
            Ok(false)
        );
        assert_eq!(
            video(Type::Equals, Property::VideoRangeType, "Bright", &dovi),
            Ok(false)
        );
    }

    #[test]
    fn timestamps() {
        let facts = VideoFacts {
            timestamp: Some(TransportStreamTimestamp::Valid),
            ..VideoFacts::default()
        };
        assert_eq!(
            video(Type::Equals, Property::VideoTimestamp, "valid", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::NotEquals, Property::VideoTimestamp, "0", &facts),
            Ok(true)
        );
        assert_eq!(
            video(Type::Equals, Property::VideoTimestamp, "late", &facts),
            Err(ConditionError::Timestamp("late".to_owned()))
        );
    }

    #[test]
    fn audio_and_images() {
        let facts = AudioFacts {
            channels: Some(6),
            profile: Some("LC".to_owned()),
            is_secondary: Some(false),
            ..AudioFacts::default()
        };
        let channels = condition(Type::LessThanEqual, Property::AudioChannels, "2", true);
        assert_eq!(audio_condition(&channels, &facts), Ok(false));
        let profile = condition(Type::Equals, Property::AudioProfile, "lc", true);
        assert_eq!(video_audio_condition(&profile, &facts), Ok(true));
        assert_eq!(
            audio_condition(&profile, &facts),
            Err(ConditionError::Property(Property::AudioProfile)),
            "no profile condition for audio files"
        );
        let secondary = condition(Type::Equals, Property::IsSecondaryAudio, "false", true);
        assert_eq!(video_audio_condition(&secondary, &facts), Ok(true));
        let width = condition(Type::LessThanEqual, Property::Width, "100", true);
        assert_eq!(image_condition(&width, Some(80), None), Ok(true));
        assert!(image_condition(&channels, Some(80), None).is_err());
    }
}
