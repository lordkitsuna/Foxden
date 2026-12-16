//! ADR 0011: a device whose user wants audio mixed to stereo on the server
//! is decided for as stereo-only. Audio with more than two channels never
//! plays directly; the video keeps its stream copy when it fits, and
//! transcodes carry two channels.

use foxden_core::dotnet_text;

use crate::MediaOptions;
use crate::device_profile::CodecProfile;
use crate::device_profile::CodecType;
use crate::device_profile::ConditionProperty;
use crate::device_profile::ConditionType;
use crate::device_profile::ProfileCondition;

/// The channels a stereo-only device gets.
pub const STEREO_CHANNELS: i32 = 2;

/// Turns `options` into the decision for a stereo-only device: one
/// `AudioChannels <= 2` condition for audio in videos and audio files (not
/// required, so unknown channel counts pass), the request's and the
/// transcoding profiles' channel limits capped at two.
pub fn apply(options: &mut MediaOptions) {
    cap_channels(options, STEREO_CHANNELS);
}

/// Decides for a device that takes at most `limit` audio channels (also
/// an administrator's per-device limit, ADR 0019): the same condition and
/// caps as [`apply`], with `limit` for two.
pub fn cap_channels(options: &mut MediaOptions, limit: i32) {
    let capped = |channels: Option<i32>| channels.map_or(limit, |channels| channels.min(limit));
    options.max_audio_channels = Some(capped(options.max_audio_channels));
    let stereo = ProfileCondition {
        condition: ConditionType::LessThanEqual,
        property: ConditionProperty::AudioChannels,
        value: limit.to_string(),
        is_required: false,
    };
    for kind in [CodecType::VideoAudio, CodecType::Audio] {
        options.profile.codec_profiles.push(CodecProfile {
            kind,
            conditions: vec![stereo.clone()],
            apply_conditions: Vec::new(),
            codec: None,
            container: None,
            sub_container: None,
        });
    }
    for transcoding in &mut options.profile.transcoding_profiles {
        let limit = transcoding
            .max_audio_channels
            .as_deref()
            .and_then(dotnet_text::parse_int);
        transcoding.max_audio_channels = Some(capped(limit).to_string());
    }
}

#[cfg(test)]
mod tests {
    use crate::MediaOptions;
    use crate::device_profile::CodecType;
    use crate::device_profile::DeviceProfile;

    #[test]
    fn caps() {
        let mut options = MediaOptions::new(DeviceProfile::default());
        super::apply(&mut options);
        assert_eq!(options.max_audio_channels, Some(2));
        let kinds: Vec<CodecType> = options
            .profile
            .codec_profiles
            .iter()
            .map(|profile| profile.kind)
            .collect();
        assert_eq!(kinds, [CodecType::VideoAudio, CodecType::Audio]);
        let condition = &options.profile.codec_profiles[0].conditions[0];
        assert_eq!(
            (condition.value.as_str(), condition.is_required),
            ("2", false)
        );
        options.max_audio_channels = Some(6);
        super::apply(&mut options);
        assert_eq!(
            options.max_audio_channels,
            Some(2),
            "a higher limit is capped"
        );
        options.max_audio_channels = Some(1);
        super::apply(&mut options);
        assert_eq!(options.max_audio_channels, Some(1), "a lower limit stays");
        let mut six = MediaOptions::new(DeviceProfile::default());
        super::cap_channels(&mut six, 6);
        assert_eq!(six.max_audio_channels, Some(6));
        assert_eq!(six.profile.codec_profiles[0].conditions[0].value, "6");
    }
}
