//! `EncoderPreset`: the encoding speed preset (Jellyfin `EncoderPreset`)
//! and its x264/x265 and SVT-AV1 spellings.

/// `EncoderPreset`, slowest to fastest after `Auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EncoderPreset {
    Auto,
    Placebo,
    Veryslow,
    Slower,
    Slow,
    Medium,
    Fast,
    Faster,
    Veryfast,
    Superfast,
    Ultrafast,
}

impl EncoderPreset {
    /// The x264/x265 name (`Auto` means veryfast).
    #[must_use]
    pub fn x26x_name(self) -> &'static str {
        match self {
            Self::Auto | Self::Veryfast => "veryfast",
            Self::Placebo => "placebo",
            Self::Veryslow => "veryslow",
            Self::Slower => "slower",
            Self::Slow => "slow",
            Self::Medium => "medium",
            Self::Fast => "fast",
            Self::Faster => "faster",
            Self::Superfast => "superfast",
            Self::Ultrafast => "ultrafast",
        }
    }

    /// The preset an x264/x265 name stands for.
    #[must_use]
    pub fn from_x26x_name(name: &str) -> Option<Self> {
        let all = [
            Self::Placebo,
            Self::Veryslow,
            Self::Slower,
            Self::Slow,
            Self::Medium,
            Self::Fast,
            Self::Faster,
            Self::Veryfast,
            Self::Superfast,
            Self::Ultrafast,
        ];
        all.into_iter()
            .find(|preset| preset.x26x_name().eq_ignore_ascii_case(name))
    }

    /// SVT-AV1's preset number (presets below 5 are too slow live).
    #[must_use]
    pub fn svt_av1_number(self) -> &'static str {
        match self {
            Self::Veryslow => "5",
            Self::Slower => "6",
            Self::Slow => "7",
            Self::Medium => "8",
            Self::Fast => "9",
            Self::Veryfast => "11",
            Self::Superfast => "12",
            Self::Ultrafast => "13",
            Self::Auto | Self::Placebo | Self::Faster => "10",
        }
    }
}
