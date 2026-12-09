//! `ChannelLayout`: an ffmpeg native channel layout (libavutil
//! `channel_layout.h`): a mask of channel positions, the channels in
//! the order of their bits, as ffmpeg's decoders hand them out.

/// A channel position: its bit in a layout's mask (`AV_CHAN_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelPosition(pub u32);

/// The positions, named as ffmpeg names them (`AV_CHAN_*`).
impl ChannelPosition {
    pub const FRONT_LEFT: Self = Self(0);
    pub const FRONT_RIGHT: Self = Self(1);
    pub const FRONT_CENTER: Self = Self(2);
    pub const LOW_FREQUENCY: Self = Self(3);
    pub const BACK_LEFT: Self = Self(4);
    pub const BACK_RIGHT: Self = Self(5);
    pub const FRONT_LEFT_OF_CENTER: Self = Self(6);
    pub const FRONT_RIGHT_OF_CENTER: Self = Self(7);
    pub const BACK_CENTER: Self = Self(8);
    pub const SIDE_LEFT: Self = Self(9);
    pub const SIDE_RIGHT: Self = Self(10);
    pub const TOP_CENTER: Self = Self(11);
    pub const TOP_FRONT_LEFT: Self = Self(12);
    pub const TOP_FRONT_CENTER: Self = Self(13);
    pub const TOP_FRONT_RIGHT: Self = Self(14);
    pub const TOP_BACK_LEFT: Self = Self(15);
    pub const TOP_BACK_CENTER: Self = Self(16);
    pub const TOP_BACK_RIGHT: Self = Self(17);
    pub const STEREO_LEFT: Self = Self(29);
    pub const STEREO_RIGHT: Self = Self(30);
    pub const WIDE_LEFT: Self = Self(31);
    pub const WIDE_RIGHT: Self = Self(32);
    pub const LOW_FREQUENCY_2: Self = Self(35);

    /// Its bit in a mask.
    #[must_use]
    pub fn bit(self) -> u64 {
        1 << self.0
    }
}

/// A native channel layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelLayout {
    mask: u64,
}

/// A layout ffmpeg names.
struct NamedLayout {
    name: &'static str,
    mask: u64,
}

/// Shorthand for the table.
const fn named(name: &'static str, mask: u64) -> NamedLayout {
    NamedLayout { name, mask }
}

/// The layouts ffmpeg names (`channel_layout_map`), in its order, which
/// `default_for` searches.
const NAMED: [NamedLayout; 37] = {
    const FL: u64 = 1 << 0;
    const FR: u64 = 1 << 1;
    const FC: u64 = 1 << 2;
    const LFE: u64 = 1 << 3;
    const BL: u64 = 1 << 4;
    const BR: u64 = 1 << 5;
    const FLC: u64 = 1 << 6;
    const FRC: u64 = 1 << 7;
    const BC: u64 = 1 << 8;
    const SL: u64 = 1 << 9;
    const SR: u64 = 1 << 10;
    const TC: u64 = 1 << 11;
    const TFL: u64 = 1 << 12;
    const TFC: u64 = 1 << 13;
    const TFR: u64 = 1 << 14;
    const TBL: u64 = 1 << 15;
    const TBC: u64 = 1 << 16;
    const TBR: u64 = 1 << 17;
    const DL: u64 = 1 << 29;
    const DR: u64 = 1 << 30;
    const WL: u64 = 1 << 31;
    const WR: u64 = 1 << 32;
    const LFE2: u64 = 1 << 35;
    const TSL: u64 = 1 << 36;
    const TSR: u64 = 1 << 37;
    const BFC: u64 = 1 << 38;
    const BFL: u64 = 1 << 39;
    const BFR: u64 = 1 << 40;
    const STEREO: u64 = FL | FR;
    const SURROUND: u64 = STEREO | FC;
    const THREE_ONE: u64 = SURROUND | LFE;
    const FOUR_ZERO: u64 = SURROUND | BC;
    const TWO_TWO: u64 = STEREO | SL | SR;
    const QUAD: u64 = STEREO | BL | BR;
    const FIVE_ZERO: u64 = SURROUND | SL | SR;
    const FIVE_ONE: u64 = FIVE_ZERO | LFE;
    const FIVE_ZERO_BACK: u64 = SURROUND | BL | BR;
    const FIVE_ONE_BACK: u64 = FIVE_ZERO_BACK | LFE;
    const SIX_ZERO_FRONT: u64 = TWO_TWO | FLC | FRC;
    const SEVEN_ONE: u64 = FIVE_ONE | BL | BR;
    const FIVE_ONE_TWO_BACK: u64 = FIVE_ONE_BACK | TFL | TFR;
    const OCTAGONAL: u64 = FIVE_ZERO | BL | BC | BR;
    const SEVEN_ONE_TWO: u64 = SEVEN_ONE | TFL | TFR;
    const SEVEN_ONE_FOUR_BACK: u64 = SEVEN_ONE_TWO | TBL | TBR;
    [
        named("mono", FC),
        named("stereo", STEREO),
        named("2.1", STEREO | LFE),
        named("3.0", SURROUND),
        named("3.0(back)", STEREO | BC),
        named("4.0", FOUR_ZERO),
        named("quad", QUAD),
        named("quad(side)", TWO_TWO),
        named("3.1", THREE_ONE),
        named("5.0", FIVE_ZERO_BACK),
        named("5.0(side)", FIVE_ZERO),
        named("4.1", FOUR_ZERO | LFE),
        named("5.1", FIVE_ONE_BACK),
        named("5.1(side)", FIVE_ONE),
        named("6.0", FIVE_ZERO | BC),
        named("6.0(front)", SIX_ZERO_FRONT),
        named("3.1.2", THREE_ONE | TFL | TFR),
        named("hexagonal", FIVE_ZERO_BACK | BC),
        named("6.1", FIVE_ONE | BC),
        named("6.1(back)", FIVE_ONE_BACK | BC),
        named("6.1(front)", SIX_ZERO_FRONT | LFE),
        named("7.0", FIVE_ZERO | BL | BR),
        named("7.0(front)", FIVE_ZERO | FLC | FRC),
        named("7.1", SEVEN_ONE),
        named("7.1(wide)", FIVE_ONE_BACK | FLC | FRC),
        named("7.1(wide-side)", FIVE_ONE | FLC | FRC),
        named("5.1.2", FIVE_ONE_TWO_BACK),
        named("octagonal", OCTAGONAL),
        named("cube", QUAD | TFL | TFR | TBL | TBR),
        named("5.1.4", FIVE_ONE_TWO_BACK | TBL | TBR),
        named("7.1.2", SEVEN_ONE_TWO),
        named("7.1.4", SEVEN_ONE_FOUR_BACK),
        named("7.2.3", SEVEN_ONE_TWO | TBC | LFE2),
        named("9.1.4", SEVEN_ONE_FOUR_BACK | FLC | FRC),
        named(
            "hexadecagonal",
            OCTAGONAL | WL | WR | TBL | TBR | TBC | TFC | TFL | TFR,
        ),
        named("downmix", DL | DR),
        named(
            "22.2",
            SEVEN_ONE_FOUR_BACK
                | FLC
                | FRC
                | BC
                | LFE2
                | TFC
                | TC
                | TSL
                | TSR
                | TBC
                | BFC
                | BFL
                | BFR,
        ),
    ]
};

impl ChannelLayout {
    /// The front centre alone.
    pub const MONO: Self = Self::from_mask(1 << 2);
    /// Front left and right.
    pub const STEREO: Self = Self::from_mask(0b11);

    /// The layout of the positions set in `mask`.
    #[must_use]
    pub const fn from_mask(mask: u64) -> Self {
        Self { mask }
    }

    /// The layout ffmpeg names `name` ("5.1(side)"), or none.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        NAMED
            .iter()
            .find(|layout| layout.name == name)
            .map(|layout| Self::from_mask(layout.mask))
    }

    /// `av_channel_layout_default`: the first named layout of `channels`
    /// channels, or none.
    #[must_use]
    pub fn default_for(channels: u16) -> Option<Self> {
        NAMED
            .iter()
            .map(|layout| Self::from_mask(layout.mask))
            .find(|layout| layout.channel_count() == channels)
    }

    /// The positions as bits.
    #[must_use]
    pub fn mask(self) -> u64 {
        self.mask
    }

    /// How many channels it has.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a mask has at most 64 bits"
    )]
    pub fn channel_count(self) -> u16 {
        self.mask.count_ones() as u16
    }

    /// Whether the layout has `position`.
    #[must_use]
    pub fn contains(self, position: ChannelPosition) -> bool {
        self.mask & position.bit() != 0
    }

    /// The positions of `mask` the layout has (`av_channel_layout_subset`).
    #[must_use]
    pub fn subset(self, mask: u64) -> u64 {
        self.mask & mask
    }

    /// The positions, in channel order.
    pub fn positions(self) -> impl Iterator<Item = ChannelPosition> {
        (0..64)
            .filter(move |bit| self.mask & (1 << bit) != 0)
            .map(ChannelPosition)
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelLayout;
    use super::ChannelPosition;

    #[test]
    fn names_and_defaults() {
        let five_one = ChannelLayout::from_name("5.1").expect("named");
        assert_eq!(five_one.channel_count(), 6);
        assert!(five_one.contains(ChannelPosition::BACK_LEFT), "5.1 is back");
        let side = ChannelLayout::from_name("5.1(side)").expect("named");
        assert!(side.contains(ChannelPosition::SIDE_LEFT));
        assert_eq!(ChannelLayout::default_for(6), Some(five_one));
        assert_eq!(ChannelLayout::default_for(1), Some(ChannelLayout::MONO));
        assert_eq!(ChannelLayout::default_for(2), Some(ChannelLayout::STEREO));
        assert_eq!(
            ChannelLayout::default_for(8),
            ChannelLayout::from_name("7.1"),
            "7.1 comes before octagonal"
        );
        assert_eq!(ChannelLayout::from_name("5.1(sides)"), None);
        let order: Vec<ChannelPosition> = five_one.positions().collect();
        assert_eq!(order[3], ChannelPosition::LOW_FREQUENCY);
        assert_eq!(order[4], ChannelPosition::BACK_LEFT);
    }
}
