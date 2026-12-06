//! `TranscodeReasons`: why a stream is not played as it is (Jellyfin's
//! `[Flags] TranscodeReason`).

use std::ops::BitOr;
use std::ops::BitOrAssign;

/// A set of `TranscodeReason` flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TranscodeReasons(u32);

/// Declares the flags with their .NET bits and names.
macro_rules! reasons {
    ($( $name:ident = $bit:literal, )+) => {
        #[expect(non_upper_case_globals, reason = "Jellyfin's flag names")]
        impl TranscodeReasons {
            $(
                #[doc = concat!("`", stringify!($name), "`.")]
                pub const $name: Self = Self(1 << $bit);
            )+

            /// Every flag with its name, in .NET's order (by value).
            const NAMED: &'static [(Self, &'static str)] = &[
                $( (Self::$name, stringify!($name)), )+
            ];
        }
    };
}

reasons! {
    ContainerNotSupported = 0,
    VideoCodecNotSupported = 1,
    AudioCodecNotSupported = 2,
    SubtitleCodecNotSupported = 3,
    AudioIsExternal = 4,
    SecondaryAudioNotSupported = 5,
    VideoProfileNotSupported = 6,
    VideoLevelNotSupported = 7,
    VideoResolutionNotSupported = 8,
    VideoBitDepthNotSupported = 9,
    VideoFramerateNotSupported = 10,
    RefFramesNotSupported = 11,
    AnamorphicVideoNotSupported = 12,
    InterlacedVideoNotSupported = 13,
    AudioChannelsNotSupported = 14,
    AudioProfileNotSupported = 15,
    AudioSampleRateNotSupported = 16,
    AudioBitDepthNotSupported = 17,
    ContainerBitrateExceedsLimit = 18,
    VideoBitrateNotSupported = 19,
    AudioBitrateNotSupported = 20,
    UnknownVideoStreamInfo = 21,
    UnknownAudioStreamInfo = 22,
    DirectPlayError = 23,
    VideoRangeTypeNotSupported = 24,
    VideoCodecTagNotSupported = 25,
    StreamCountExceedsLimit = 26,
}

impl TranscodeReasons {
    /// No reason.
    pub const NONE: Self = Self(0);

    /// `StreamBuilder.ContainerReasons`.
    pub const CONTAINER: Self =
        Self(Self::ContainerNotSupported.0 | Self::ContainerBitrateExceedsLimit.0);

    /// `StreamBuilder.AudioCodecReasons`.
    pub const AUDIO_CODEC: Self = Self(
        Self::AudioBitrateNotSupported.0
            | Self::AudioChannelsNotSupported.0
            | Self::AudioProfileNotSupported.0
            | Self::AudioSampleRateNotSupported.0
            | Self::SecondaryAudioNotSupported.0
            | Self::AudioBitDepthNotSupported.0
            | Self::AudioIsExternal.0,
    );

    /// `StreamBuilder.AudioReasons`.
    pub const AUDIO: Self = Self(Self::AudioCodecNotSupported.0 | Self::AUDIO_CODEC.0);

    /// `StreamBuilder.VideoCodecReasons`.
    pub const VIDEO_CODEC: Self = Self(
        Self::VideoResolutionNotSupported.0
            | Self::AnamorphicVideoNotSupported.0
            | Self::InterlacedVideoNotSupported.0
            | Self::VideoBitDepthNotSupported.0
            | Self::VideoBitrateNotSupported.0
            | Self::VideoFramerateNotSupported.0
            | Self::VideoLevelNotSupported.0
            | Self::RefFramesNotSupported.0
            | Self::VideoRangeTypeNotSupported.0
            | Self::VideoProfileNotSupported.0,
    );

    /// `StreamBuilder.VideoReasons`.
    pub const VIDEO: Self = Self(Self::VideoCodecNotSupported.0 | Self::VIDEO_CODEC.0);

    /// `StreamBuilder.DirectStreamReasons`.
    pub const DIRECT_STREAM: Self =
        Self(Self::AUDIO.0 | Self::ContainerNotSupported.0 | Self::VideoCodecTagNotSupported.0);

    /// Whether no flag is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether any flag of `other` is set.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// The flags set in both.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// These flags without those of `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The .NET value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The names of the flags set, in .NET's order.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        Self::NAMED
            .iter()
            .filter(move |(flag, _)| self.intersects(*flag))
            .map(|(_, name)| *name)
    }

    /// The flag named `name` (exact case).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMED
            .iter()
            .find(|(_, flag_name)| *flag_name == name)
            .map(|(flag, _)| *flag)
    }
}

impl BitOr for TranscodeReasons {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for TranscodeReasons {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

#[cfg(test)]
mod tests {
    use super::TranscodeReasons;

    #[test]
    fn flags() {
        let reasons = TranscodeReasons::StreamCountExceedsLimit
            | TranscodeReasons::ContainerNotSupported
            | TranscodeReasons::AudioIsExternal;
        let names: Vec<&str> = reasons.names().collect();
        assert_eq!(
            names,
            [
                "ContainerNotSupported",
                "AudioIsExternal",
                "StreamCountExceedsLimit"
            ]
        );
        assert_eq!(reasons.bits(), 1 | 16 | (1 << 26));
        assert!(reasons.intersects(TranscodeReasons::AUDIO));
        assert!(!reasons.intersects(TranscodeReasons::VIDEO));
        assert_eq!(
            reasons.difference(TranscodeReasons::AUDIO),
            TranscodeReasons::StreamCountExceedsLimit | TranscodeReasons::ContainerNotSupported
        );
        assert_eq!(
            TranscodeReasons::from_name("DirectPlayError"),
            Some(TranscodeReasons::DirectPlayError)
        );
        assert!(TranscodeReasons::NONE.is_empty());
        assert_eq!(TranscodeReasons::NAMED.len(), 27);
    }
}
