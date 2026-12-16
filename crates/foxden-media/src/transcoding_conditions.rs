//! `StreamBuilder.ApplyTranscodingConditions`: profile conditions turned
//! into limits on what the transcoder produces.
//!
//! `GreaterThanEqual` cannot be expressed and changes nothing. Codec-specific
//! values (level, profile, range type, codec tag) need a qualifier (the
//! codec); the rest are either plain limits (`enable_non_qualified`) or
//! options set for the qualifier or for every codec.

use foxden_core::dotnet_text;

use crate::device_profile::ConditionProperty;
use crate::device_profile::ConditionType;
use crate::device_profile::ProfileCondition;
use crate::device_profile::VideoRangeType;
use crate::stream_info::StreamInfo;

/// Which conditions apply: those for the qualifier's codec, those for
/// every codec, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConditionScope<'a> {
    pub qualifier: Option<&'a str>,
    pub qualified: bool,
    pub non_qualified: bool,
}

impl<'a> ConditionScope<'a> {
    /// Both kinds of condition, for `qualifier`.
    #[must_use]
    pub const fn all(qualifier: Option<&'a str>) -> Self {
        Self {
            qualifier,
            qualified: true,
            non_qualified: true,
        }
    }

    fn qualifier(self) -> Option<&'a str> {
        self.qualifier.filter(|qualifier| !qualifier.is_empty())
    }

    /// Whether an option set for the qualifier (or for every codec
    /// without one) applies.
    fn option_enabled(self) -> bool {
        if self.qualifier().is_some() {
            self.qualified
        } else {
            self.non_qualified
        }
    }
}

/// Applies `conditions` to `info`.
pub fn apply<'c>(
    info: &mut StreamInfo<'_>,
    conditions: impl IntoIterator<Item = &'c ProfileCondition>,
    scope: ConditionScope<'_>,
) {
    for condition in conditions {
        if condition.value.is_empty() {
            continue;
        }
        apply_one(info, condition, scope);
    }
}

fn apply_one(info: &mut StreamInfo<'_>, condition: &ProfileCondition, scope: ConditionScope<'_>) {
    use ConditionProperty as Property;
    let qualifier = scope.qualifier();
    match condition.property {
        Property::AudioBitrate
        | Property::AudioSampleRate
        | Property::Height
        | Property::VideoBitrate
        | Property::Width
            if scope.non_qualified =>
        {
            apply_limit(info, condition);
        }
        Property::VideoFramerate if scope.non_qualified => {
            if let Some(number) = dotnet_text::parse_float(&condition.value)
                && let Some(value) = target(condition, number, info.max_framerate)
            {
                info.max_framerate = Some(value);
            }
        }
        Property::AudioChannels | Property::RefFrames | Property::VideoBitDepth
            if scope.option_enabled() =>
        {
            apply_int_option(info, condition, qualifier);
        }
        Property::IsAvc if scope.non_qualified => {
            info.require_avc |= flag_required(condition);
        }
        Property::IsAnamorphic if scope.non_qualified => {
            info.require_non_anamorphic |= flag_required(condition);
        }
        Property::IsInterlaced if scope.option_enabled() => {
            let deinterlace = matches!(
                (
                    dotnet_text::parse_bool(&condition.value),
                    condition.condition
                ),
                (Some(false), ConditionType::Equals) | (Some(true), ConditionType::NotEquals)
            );
            if deinterlace {
                info.set_option(qualifier, "deinterlace", "true".to_owned());
            }
        }
        Property::VideoLevel => {
            if let Some(qualifier) = qualifier {
                apply_level(info, condition, qualifier);
            }
        }
        Property::VideoProfile | Property::VideoRangeType | Property::VideoCodecTag => {
            if let Some(qualifier) = qualifier {
                apply_list_option(info, condition, qualifier);
            }
        }
        _ => {}
    }
}

/// The new value for a limit or option: `Equals` sets it,
/// `LessThanEqual` lowers it; other comparisons leave it (`None`).
fn target<T: Copy + PartialOrd>(
    condition: &ProfileCondition,
    number: T,
    current: Option<T>,
) -> Option<T> {
    match (condition.condition, current) {
        (ConditionType::LessThanEqual, Some(current)) if current < number => Some(current),
        (ConditionType::Equals | ConditionType::LessThanEqual, _) => Some(number),
        _ => None,
    }
}

/// The plain integer limits: bitrates, sample rate and size.
fn apply_limit(info: &mut StreamInfo<'_>, condition: &ProfileCondition) {
    let Some(number) = dotnet_text::parse_int(&condition.value) else {
        return;
    };
    let field = match condition.property {
        ConditionProperty::AudioBitrate => &mut info.audio_bitrate,
        ConditionProperty::AudioSampleRate => &mut info.audio_sample_rate,
        ConditionProperty::Height => &mut info.max_height,
        ConditionProperty::VideoBitrate => &mut info.video_bitrate,
        _ => &mut info.max_width,
    };
    if let Some(value) = target(condition, number, *field) {
        *field = Some(value);
    }
}

/// Audio channels, reference frames and bit depth: options compared with
/// the current target.
fn apply_int_option(
    info: &mut StreamInfo<'_>,
    condition: &ProfileCondition,
    qualifier: Option<&str>,
) {
    let Some(number) = dotnet_text::parse_int(&condition.value) else {
        return;
    };
    let (name, current) = match condition.property {
        ConditionProperty::AudioChannels => {
            ("audiochannels", info.target_audio_channels(qualifier))
        }
        ConditionProperty::RefFrames => ("maxrefframes", info.target_ref_frames(qualifier)),
        _ => ("videobitdepth", info.target_video_bit_depth(qualifier)),
    };
    if let Some(value) = target(condition, number, current) {
        info.set_option(qualifier, name, value.to_string());
    }
}

/// The level, compared with the current target level (a decimal).
fn apply_level(info: &mut StreamInfo<'_>, condition: &ProfileCondition, qualifier: &str) {
    let Some(number) = dotnet_text::parse_int(&condition.value) else {
        return;
    };
    let current = info.target_video_level(Some(qualifier));
    if let Some(level) = target(condition, f64::from(number), current) {
        info.set_option(Some(qualifier), "level", level.to_string());
    }
}

/// `IsAvc` and `IsAnamorphic`: whether the condition asks for the flag
/// to be true (for anamorphic: to be avoided).
fn flag_required(condition: &ProfileCondition) -> bool {
    matches!(
        (
            dotnet_text::parse_bool(&condition.value),
            condition.condition
        ),
        (Some(true), ConditionType::Equals) | (Some(false), ConditionType::NotEquals)
    )
}

/// Profile, range type and codec tag: `|`-separated values written as a
/// comma-separated option. `EqualsAny` keeps a current value that is
/// listed; for the range type `NotEquals` lists every other type.
fn apply_list_option(info: &mut StreamInfo<'_>, condition: &ProfileCondition, qualifier: &str) {
    let (name, trim, ignore_case) = match condition.property {
        // Jellyfin neither trims profiles nor ignores their case.
        ConditionProperty::VideoProfile => ("profile", false, false),
        ConditionProperty::VideoRangeType => ("rangetype", true, true),
        _ => ("codectag", true, true),
    };
    let values: Vec<&str> = condition
        .value
        .split('|')
        .map(|value| if trim { value.trim() } else { value })
        .filter(|value| !value.is_empty())
        .collect();
    let joined = match condition.condition {
        ConditionType::Equals => values.join(","),
        ConditionType::NotEquals if name == "rangetype" => {
            let others: Vec<&str> = VideoRangeType::ALL
                .iter()
                .map(|range| range.as_str())
                .filter(|range| !values.contains(range))
                .collect();
            others.join(",")
        }
        ConditionType::EqualsAny => {
            let current = info
                .option(Some(qualifier), name)
                .filter(|current| !current.is_empty());
            let listed = current.filter(|current| {
                values.iter().any(|value| {
                    if ignore_case {
                        value.eq_ignore_ascii_case(current)
                    } else {
                        value == current
                    }
                })
            });
            match listed {
                Some(current) => current.to_owned(),
                None => values.join(","),
            }
        }
        _ => return,
    };
    info.set_option(Some(qualifier), name, joined);
}

#[cfg(test)]
mod tests {
    use super::ConditionScope;
    use crate::device_profile::ConditionProperty as Property;
    use crate::device_profile::ConditionType as Type;
    use crate::device_profile::ProfileCondition;
    use crate::device_profile::ProfileType;
    use crate::media_source::MediaSource;
    use crate::stream_info::StreamInfo;

    fn condition(condition: Type, property: Property, value: &str) -> ProfileCondition {
        ProfileCondition {
            condition,
            property,
            value: value.to_owned(),
            is_required: false,
        }
    }

    const H264: ConditionScope<'static> = ConditionScope::all(Some("h264"));

    #[test]
    fn limits() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        let conditions = [
            condition(Type::LessThanEqual, Property::Width, "1920"),
            condition(Type::LessThanEqual, Property::Width, "3840"),
            condition(Type::Equals, Property::Height, "1080"),
            condition(Type::GreaterThanEqual, Property::VideoBitrate, "1"),
            condition(Type::LessThanEqual, Property::AudioBitrate, ""),
            condition(Type::LessThanEqual, Property::AudioSampleRate, "x"),
            condition(Type::LessThanEqual, Property::VideoFramerate, "29.97"),
            condition(Type::NotEquals, Property::IsAvc, "false"),
            condition(Type::Equals, Property::IsAnamorphic, "false"),
        ];
        super::apply(&mut info, &conditions, H264);
        assert_eq!(info.max_width, Some(1920));
        assert_eq!(info.max_height, Some(1080));
        assert_eq!(info.video_bitrate, None, "GreaterThanEqual skipped");
        assert_eq!(info.audio_bitrate, None, "empty value");
        assert_eq!(info.audio_sample_rate, None, "unparsable");
        assert_eq!(info.max_framerate, Some(29.97));
        assert!(info.require_avc);
        assert!(!info.require_non_anamorphic);
        let only_qualified = ConditionScope {
            non_qualified: false,
            ..H264
        };
        let plain = [
            condition(Type::Equals, Property::Width, "640"),
            condition(Type::Equals, Property::VideoFramerate, "60"),
            condition(Type::Equals, Property::IsAnamorphic, "true"),
        ];
        super::apply(&mut info, &plain, only_qualified);
        assert_eq!(info.max_width, Some(1920), "a plain limit");
        assert_eq!(info.max_framerate, Some(29.97));
        assert!(!info.require_non_anamorphic);
        info.require_avc = false;
        let avc = [condition(Type::Equals, Property::IsAvc, "true")];
        super::apply(&mut info, &avc, only_qualified);
        assert!(!info.require_avc);
    }

    #[test]
    fn options() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        let conditions = [
            condition(Type::LessThanEqual, Property::RefFrames, "4"),
            condition(Type::LessThanEqual, Property::RefFrames, "16"),
            condition(Type::Equals, Property::VideoBitDepth, "10"),
            condition(Type::NotEquals, Property::AudioChannels, "6"),
            condition(Type::LessThanEqual, Property::VideoLevel, "51"),
            condition(Type::LessThanEqual, Property::VideoLevel, "41"),
            condition(Type::Equals, Property::IsInterlaced, "false"),
        ];
        super::apply(&mut info, &conditions, H264);
        assert_eq!(
            info.stream_options(),
            [
                ("h264-maxrefframes".to_owned(), "4".to_owned()),
                ("h264-videobitdepth".to_owned(), "10".to_owned()),
                ("h264-level".to_owned(), "41".to_owned()),
                ("h264-deinterlace".to_owned(), "true".to_owned()),
            ]
        );
        super::apply(
            &mut info,
            &[condition(Type::Equals, Property::VideoLevel, "40")],
            ConditionScope::all(None),
        );
        assert_eq!(
            info.stream_options().len(),
            4,
            "the level needs a qualifier"
        );
        let unqualified = ConditionScope {
            qualified: false,
            ..H264
        };
        super::apply(
            &mut info,
            &[condition(Type::Equals, Property::RefFrames, "1")],
            unqualified,
        );
        assert_eq!(info.option(Some("h264"), "maxrefframes"), Some("4"));
    }

    #[test]
    fn audio_channels_respect_the_limit() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Audio);
        info.transcoding_max_audio_channels = Some(2);
        let six = [condition(Type::LessThanEqual, Property::AudioChannels, "6")];
        super::apply(&mut info, &six, ConditionScope::all(None));
        assert_eq!(info.option(None, "audiochannels"), Some("2"));
    }

    #[test]
    fn lists() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        let conditions = [
            condition(
                Type::EqualsAny,
                Property::VideoProfile,
                "high|main||baseline",
            ),
            condition(Type::EqualsAny, Property::VideoProfile, "main|high"),
            condition(Type::EqualsAny, Property::VideoCodecTag, " avc1 | hvc1 "),
            condition(
                Type::NotEquals,
                Property::VideoRangeType,
                "DOVI|DOVIWithEL|HDR10Plus|DOVIWithHDR10|DOVIWithHLG|DOVIWithSDR|DOVIWithHDR10Plus|DOVIWithELHDR10Plus|DOVIInvalid|Unknown",
            ),
            condition(Type::NotEquals, Property::VideoProfile, "high"),
        ];
        super::apply(&mut info, &conditions, H264);
        assert_eq!(
            info.option(Some("h264"), "profile"),
            Some("main,high"),
            "high,main,... is not one value"
        );
        assert_eq!(info.option(Some("h264"), "codectag"), Some("avc1,hvc1"));
        assert_eq!(
            info.option(Some("h264"), "rangetype"),
            Some("SDR,HDR10,HLG")
        );
    }

    #[test]
    fn current_values() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        info.set_option(Some("h264"), "profile", "high".to_owned());
        super::apply(
            &mut info,
            &[condition(
                Type::EqualsAny,
                Property::VideoProfile,
                "main|high",
            )],
            H264,
        );
        assert_eq!(info.option(Some("h264"), "profile"), Some("high"), "kept");
        super::apply(
            &mut info,
            &[condition(
                Type::EqualsAny,
                Property::VideoProfile,
                "main|HIGH",
            )],
            H264,
        );
        assert_eq!(
            info.option(Some("h264"), "profile"),
            Some("main,HIGH"),
            "profiles keep case"
        );
        info.set_option(Some("h264"), "codectag", "HVC1".to_owned());
        super::apply(
            &mut info,
            &[condition(
                Type::EqualsAny,
                Property::VideoCodecTag,
                "avc1|hvc1",
            )],
            H264,
        );
        assert_eq!(info.option(Some("h264"), "codectag"), Some("HVC1"));
    }

    #[test]
    fn plain_lists() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        let spaced = [condition(
            Type::Equals,
            Property::VideoProfile,
            "high| main",
        )];
        super::apply(&mut info, &spaced, H264);
        assert_eq!(
            info.option(Some("h264"), "profile"),
            Some("high, main"),
            "not trimmed"
        );
        super::apply(
            &mut info,
            &[condition(
                Type::Equals,
                Property::VideoRangeType,
                "SDR | HDR10",
            )],
            H264,
        );
        assert_eq!(info.option(Some("h264"), "rangetype"), Some("SDR,HDR10"));
        super::apply(
            &mut info,
            &[condition(Type::Equals, Property::VideoProfile, "high")],
            ConditionScope::all(None),
        );
        assert_eq!(info.option(None, "profile"), None, "needs a qualifier");
    }
}
