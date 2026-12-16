//! `ChannelLayout`: an audio stream's channel layout as ffmpeg keeps it
//! (`AVChannelLayout` in native or unspecified order) and describes it
//! (`av_channel_layout_describe`).

/// Channel bits (`AV_CH_*`).
pub const FRONT_LEFT: u64 = 1 << 0;
pub const FRONT_RIGHT: u64 = 1 << 1;
pub const FRONT_CENTER: u64 = 1 << 2;
pub const LOW_FREQUENCY: u64 = 1 << 3;
pub const BACK_LEFT: u64 = 1 << 4;
pub const BACK_RIGHT: u64 = 1 << 5;
pub const FRONT_LEFT_OF_CENTER: u64 = 1 << 6;
pub const FRONT_RIGHT_OF_CENTER: u64 = 1 << 7;
pub const BACK_CENTER: u64 = 1 << 8;
pub const SIDE_LEFT: u64 = 1 << 9;
pub const SIDE_RIGHT: u64 = 1 << 10;
pub const TOP_CENTER: u64 = 1 << 11;
pub const TOP_FRONT_LEFT: u64 = 1 << 12;
pub const TOP_FRONT_CENTER: u64 = 1 << 13;
pub const TOP_FRONT_RIGHT: u64 = 1 << 14;
pub const TOP_BACK_LEFT: u64 = 1 << 15;
pub const TOP_BACK_RIGHT: u64 = 1 << 17;
pub const WIDE_LEFT: u64 = 1 << 31;
pub const WIDE_RIGHT: u64 = 1 << 32;
pub const SURROUND_DIRECT_LEFT: u64 = 1 << 33;
pub const SURROUND_DIRECT_RIGHT: u64 = 1 << 34;
pub const LOW_FREQUENCY_2: u64 = 1 << 35;

/// Named layouts (`AV_CH_LAYOUT_*`).
pub const MONO: u64 = FRONT_CENTER;
pub const STEREO: u64 = FRONT_LEFT | FRONT_RIGHT;
pub const SURROUND: u64 = STEREO | FRONT_CENTER;
pub const TWO_ONE: u64 = STEREO | BACK_CENTER;
pub const FOUR_POINT_ZERO: u64 = SURROUND | BACK_CENTER;
pub const TWO_TWO: u64 = STEREO | SIDE_LEFT | SIDE_RIGHT;
pub const QUAD: u64 = STEREO | BACK_LEFT | BACK_RIGHT;
pub const FIVE_POINT_ZERO: u64 = SURROUND | SIDE_LEFT | SIDE_RIGHT;
pub const FIVE_POINT_ONE: u64 = FIVE_POINT_ZERO | LOW_FREQUENCY;
pub const FIVE_POINT_ZERO_BACK: u64 = SURROUND | BACK_LEFT | BACK_RIGHT;
pub const FIVE_POINT_ONE_BACK: u64 = FIVE_POINT_ZERO_BACK | LOW_FREQUENCY;
pub const SIX_POINT_ONE: u64 = FIVE_POINT_ONE | BACK_CENTER;
pub const SIX_POINT_ONE_BACK: u64 = FIVE_POINT_ONE_BACK | BACK_CENTER;
pub const SEVEN_POINT_ONE: u64 = FIVE_POINT_ONE | BACK_LEFT | BACK_RIGHT;
pub const SEVEN_POINT_ONE_WIDE_BACK: u64 =
    FIVE_POINT_ONE_BACK | FRONT_LEFT_OF_CENTER | FRONT_RIGHT_OF_CENTER;
pub const FIVE_POINT_ONE_POINT_TWO_BACK: u64 =
    FIVE_POINT_ONE_BACK | TOP_FRONT_LEFT | TOP_FRONT_RIGHT;

/// `channel_layout_map`: names of known masks, first match wins.
const NAMES: &[(&str, u64)] = &[
    ("mono", MONO),
    ("stereo", STEREO),
    ("2.1", STEREO | LOW_FREQUENCY),
    ("3.0", SURROUND),
    ("3.0(back)", TWO_ONE),
    ("4.0", FOUR_POINT_ZERO),
    ("quad", QUAD),
    ("quad(side)", TWO_TWO),
    ("3.1", SURROUND | LOW_FREQUENCY),
    ("5.0", FIVE_POINT_ZERO_BACK),
    ("5.0(side)", FIVE_POINT_ZERO),
    ("4.1", FOUR_POINT_ZERO | LOW_FREQUENCY),
    ("5.1", FIVE_POINT_ONE_BACK),
    ("5.1(side)", FIVE_POINT_ONE),
    ("6.0", FIVE_POINT_ZERO | BACK_CENTER),
    (
        "6.0(front)",
        TWO_TWO | FRONT_LEFT_OF_CENTER | FRONT_RIGHT_OF_CENTER,
    ),
    (
        "3.1.2",
        SURROUND | LOW_FREQUENCY | TOP_FRONT_LEFT | TOP_FRONT_RIGHT,
    ),
    ("hexagonal", FIVE_POINT_ZERO_BACK | BACK_CENTER),
    ("6.1", SIX_POINT_ONE),
    ("6.1(back)", SIX_POINT_ONE_BACK),
    (
        "6.1(front)",
        TWO_TWO | FRONT_LEFT_OF_CENTER | FRONT_RIGHT_OF_CENTER | LOW_FREQUENCY,
    ),
    ("7.0", FIVE_POINT_ZERO | BACK_LEFT | BACK_RIGHT),
    (
        "7.0(front)",
        FIVE_POINT_ZERO | FRONT_LEFT_OF_CENTER | FRONT_RIGHT_OF_CENTER,
    ),
    ("7.1", SEVEN_POINT_ONE),
    ("7.1(wide)", SEVEN_POINT_ONE_WIDE_BACK),
    (
        "7.1(wide-side)",
        FIVE_POINT_ONE | FRONT_LEFT_OF_CENTER | FRONT_RIGHT_OF_CENTER,
    ),
    ("5.1.2", FIVE_POINT_ONE_POINT_TWO_BACK),
    (
        "octagonal",
        FIVE_POINT_ZERO | BACK_LEFT | BACK_CENTER | BACK_RIGHT,
    ),
    (
        "cube",
        QUAD | TOP_FRONT_LEFT | TOP_FRONT_RIGHT | TOP_BACK_LEFT | TOP_BACK_RIGHT,
    ),
    (
        "5.1.4",
        FIVE_POINT_ONE_POINT_TWO_BACK | TOP_BACK_LEFT | TOP_BACK_RIGHT,
    ),
    ("7.1.2", SEVEN_POINT_ONE | TOP_FRONT_LEFT | TOP_FRONT_RIGHT),
    (
        "7.1.4",
        SEVEN_POINT_ONE | TOP_FRONT_LEFT | TOP_FRONT_RIGHT | TOP_BACK_LEFT | TOP_BACK_RIGHT,
    ),
];

/// `channel_names`' abbreviations by bit, for masks without a name.
const CHANNEL_NAMES: &[(u32, &str)] = &[
    (0, "FL"),
    (1, "FR"),
    (2, "FC"),
    (3, "LFE"),
    (4, "BL"),
    (5, "BR"),
    (6, "FLC"),
    (7, "FRC"),
    (8, "BC"),
    (9, "SL"),
    (10, "SR"),
    (11, "TC"),
    (12, "TFL"),
    (13, "TFC"),
    (14, "TFR"),
    (15, "TBL"),
    (16, "TBC"),
    (17, "TBR"),
    (29, "DL"),
    (30, "DR"),
    (31, "WL"),
    (32, "WR"),
    (33, "SDL"),
    (34, "SDR"),
    (35, "LFE2"),
    (36, "TSL"),
    (37, "TSR"),
    (38, "BFC"),
    (39, "BFL"),
    (40, "BFR"),
    (41, "SSL"),
    (42, "SSR"),
    (43, "TTL"),
    (44, "TTR"),
];

/// A channel layout: a set of speaker positions in native order, or just a
/// count (ffprobe prints no layout for that).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLayout {
    Unspecified,
    Native(u64),
}

impl ChannelLayout {
    /// The layout of `mask` (0 is unspecified, as `av_channel_layout_from_mask`
    /// refuses it).
    #[must_use]
    pub fn from_mask(mask: u64) -> Self {
        if mask == 0 {
            Self::Unspecified
        } else {
            Self::Native(mask)
        }
    }

    /// One of a codec's layouts by channel count (`table[channels - 1]`), or
    /// unspecified past its end.
    #[must_use]
    pub fn by_count(table: &[u64], channels: u32) -> Self {
        let index = usize::try_from(channels)
            .ok()
            .and_then(|count| count.checked_sub(1));
        index
            .and_then(|index| table.get(index))
            .map_or(Self::Unspecified, |mask| Self::Native(*mask))
    }

    /// The channel count of a native layout.
    #[must_use]
    pub fn channels(self) -> Option<u32> {
        match self {
            Self::Unspecified => None,
            Self::Native(mask) => Some(mask.count_ones()),
        }
    }

    /// What ffprobe prints as `channel_layout`: a name, or the channels
    /// spelled out (`"3 channels (FL+FR+LFE2)"`); `None` when unspecified.
    #[must_use]
    pub fn describe(self) -> Option<String> {
        let Self::Native(mask) = self else {
            return None;
        };
        if let Some((name, _)) = NAMES.iter().find(|(_, known)| *known == mask) {
            return Some((*name).to_owned());
        }
        let mut names = Vec::new();
        for bit in 0..64_u32 {
            if mask & (1 << bit) != 0 {
                let name = CHANNEL_NAMES
                    .iter()
                    .find(|(known, _)| *known == bit)
                    .map_or_else(|| format!("USR{bit}"), |(_, name)| (*name).to_owned());
                names.push(name);
            }
        }
        Some(format!(
            "{} channels ({})",
            mask.count_ones(),
            names.join("+")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_counts_and_spelled_out_masks() {
        assert_eq!(
            ChannelLayout::Native(FIVE_POINT_ONE_BACK)
                .describe()
                .as_deref(),
            Some("5.1")
        );
        assert_eq!(
            ChannelLayout::Native(FIVE_POINT_ONE).describe().as_deref(),
            Some("5.1(side)")
        );
        assert_eq!(
            ChannelLayout::Native(STEREO | LOW_FREQUENCY_2)
                .describe()
                .as_deref(),
            Some("3 channels (FL+FR+LFE2)")
        );
        assert_eq!(ChannelLayout::Unspecified.describe(), None);
        assert_eq!(
            ChannelLayout::by_count(&[MONO, STEREO], 2),
            ChannelLayout::Native(STEREO)
        );
        assert_eq!(
            ChannelLayout::by_count(&[MONO], 3),
            ChannelLayout::Unspecified
        );
    }
}
