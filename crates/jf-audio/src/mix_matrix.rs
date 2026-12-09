//! `MixMatrix`: gains from input channels to output channels, and the
//! one swresample builds for `-ac` (`swr_build_matrix2` with its default
//! options: centre and surround at -3 dB, the LFE dropped, no matrix
//! encoding).

use std::f64::consts::FRAC_1_SQRT_2;
use std::f64::consts::SQRT_2;

use crate::channel_layout::ChannelLayout;
use crate::channel_layout::ChannelPosition;

/// Gains from the channels of one layout to those of another: one row
/// per output channel, one gain per input channel.
#[derive(Debug, Clone, PartialEq)]
pub struct MixMatrix {
    input: ChannelLayout,
    output: ChannelLayout,
    inputs: usize,
    outputs: usize,
    /// Row by row: output `o`'s gain for input `i` at `o * inputs + i`.
    gains: Vec<f64>,
}

/// The kind of samples a mix writes, which decides whether swresample
/// keeps its rematrix within full scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleType {
    /// Floats: gains above 1 are kept.
    Float,
    /// Integers: rows are normalised so no output exceeds full scale.
    Integer,
}

/// Two channels mixed left to left and right to right.
#[derive(Debug, Clone, Copy)]
struct Pair {
    left: ChannelPosition,
    right: ChannelPosition,
}

/// swresample's `clev` and `slev`: `C_30DB` stored in a float option.
const MIX_LEVEL: f64 = std::f32::consts::FRAC_1_SQRT_2 as f64;

/// The channels the matrix is built over (`NUM_NAMED_CHANNELS`); other
/// positions only pass through.
const NAMED_CHANNELS: usize = 18;

impl MixMatrix {
    /// A matrix from `input` to `output` of `gains`, row by row; none
    /// when there is not one gain per input for each output.
    #[must_use]
    pub fn try_new(input: ChannelLayout, output: ChannelLayout, gains: Vec<f64>) -> Option<Self> {
        let inputs = usize::from(input.channel_count());
        let outputs = usize::from(output.channel_count());
        (inputs > 0 && outputs > 0 && gains.len() == inputs * outputs).then_some(Self {
            input,
            output,
            inputs,
            outputs,
            gains,
        })
    }

    /// The matrix swresample mixes `input` to `output` with when
    /// ffmpeg is given `-ac` for output of `samples`. None for layouts it refuses (and
    /// 22.2, which it only half handles).
    ///
    /// # Panics
    /// Never: 22.2 is in the layout table.
    #[must_use]
    pub fn rematrix(
        input: ChannelLayout,
        output: ChannelLayout,
        samples: SampleType,
    ) -> Option<Self> {
        let input = clean(input);
        let output = clean(output);
        let downmix = ChannelPosition::STEREO_LEFT.bit() | ChannelPosition::STEREO_RIGHT.bit();
        let output = if output.mask() == downmix && input.subset(downmix) == 0 {
            ChannelLayout::STEREO
        } else {
            output
        };
        let input = if input.mask() == downmix && output.subset(downmix) == 0 {
            ChannelLayout::STEREO
        } else {
            input
        };
        let twenty_two = ChannelLayout::from_name("22.2").expect("22.2 is named");
        if input == twenty_two || !is_sane(input) || !is_sane(output) {
            return None;
        }
        let mut named = [[0.0_f64; NAMED_CHANNELS]; NAMED_CHANNELS];
        for position in input.positions() {
            let index = position.0 as usize;
            if index < NAMED_CHANNELS && output.contains(position) {
                named[index][index] = 1.0;
            }
        }
        fold(&mut named, input, output)?;
        let mut gains = Vec::new();
        let mut largest_row: f64 = 0.0;
        for out_position in output.positions() {
            let mut row_sum = 0.0;
            for in_position in input.positions() {
                let (out_index, in_index) = (out_position.0 as usize, in_position.0 as usize);
                let gain = if out_index < NAMED_CHANNELS && in_index < NAMED_CHANNELS {
                    named[out_index][in_index]
                } else if out_position == in_position {
                    1.0
                } else {
                    0.0
                };
                row_sum += gain.abs();
                gains.push(gain);
            }
            largest_row = largest_row.max(row_sum);
        }
        let largest_allowed = match samples {
            SampleType::Integer => 1.0,
            SampleType::Float => f64::from(i32::MAX),
        };
        if largest_row > largest_allowed {
            let divisor = largest_row / largest_allowed;
            for gain in &mut gains {
                *gain /= divisor;
            }
        }
        Self::try_new(input, output, gains)
    }

    /// The layout mixed from.
    #[must_use]
    pub fn input_layout(&self) -> ChannelLayout {
        self.input
    }

    /// The layout mixed to.
    #[must_use]
    pub fn output_layout(&self) -> ChannelLayout {
        self.output
    }

    /// The input channel count.
    #[must_use]
    pub fn inputs(&self) -> usize {
        self.inputs
    }

    /// The output channel count.
    #[must_use]
    pub fn outputs(&self) -> usize {
        self.outputs
    }

    /// Output `output`'s gain for input `input`.
    #[must_use]
    pub fn gain(&self, output: usize, input: usize) -> f64 {
        self.gains[output * self.inputs + input]
    }
}

/// `clean_layout`: one channel that is not the centre is mono.
fn clean(layout: ChannelLayout) -> ChannelLayout {
    if layout.channel_count() == 1 && !layout.contains(ChannelPosition::FRONT_CENTER) {
        ChannelLayout::MONO
    } else {
        layout
    }
}

/// `sane_layout`: a front speaker, and pairs complete.
fn is_sane(layout: ChannelLayout) -> bool {
    let pair = |left: ChannelPosition, right: ChannelPosition| {
        let both = layout.subset(left.bit() | right.bit());
        both == 0 || both.count_ones() == 2
    };
    let surround = ChannelPosition::FRONT_LEFT.bit()
        | ChannelPosition::FRONT_RIGHT.bit()
        | ChannelPosition::FRONT_CENTER.bit();
    layout.subset(surround) != 0
        && pair(ChannelPosition::FRONT_LEFT, ChannelPosition::FRONT_RIGHT)
        && pair(ChannelPosition::SIDE_LEFT, ChannelPosition::SIDE_RIGHT)
        && pair(ChannelPosition::BACK_LEFT, ChannelPosition::BACK_RIGHT)
        && pair(
            ChannelPosition::FRONT_LEFT_OF_CENTER,
            ChannelPosition::FRONT_RIGHT_OF_CENTER,
        )
        && pair(
            ChannelPosition::TOP_FRONT_LEFT,
            ChannelPosition::TOP_FRONT_RIGHT,
        )
        && layout.channel_count() < 64
}

/// Gains over the named channels, indexed `[output][input]`.
type Named = [[f64; NAMED_CHANNELS]; NAMED_CHANNELS];

/// Adds `gain` to output `to`'s share of input `from`.
fn add(named: &mut Named, to: ChannelPosition, from: ChannelPosition, gain: f64) {
    named[to.0 as usize][from.0 as usize] += gain;
}

/// Adds `gain` from the input pair `from` to the output pair `to`, left
/// to left and right to right.
fn add_pair(named: &mut Named, to: Pair, from: Pair, gain: f64) {
    add(named, to.left, from.left, gain);
    add(named, to.right, from.right, gain);
}

/// The pair of `left` and `right`.
fn pair(left: ChannelPosition, right: ChannelPosition) -> Pair {
    Pair { left, right }
}

/// The folding rules of `swr_build_matrix2` for the input channels the
/// output lacks; none where swresample would assert.
#[expect(
    clippy::too_many_lines,
    reason = "one rule per position, as in swresample"
)]
fn fold(named: &mut Named, input: ChannelLayout, output: ChannelLayout) -> Option<()> {
    let front = pair(ChannelPosition::FRONT_LEFT, ChannelPosition::FRONT_RIGHT);
    let back = pair(ChannelPosition::BACK_LEFT, ChannelPosition::BACK_RIGHT);
    let side = pair(ChannelPosition::SIDE_LEFT, ChannelPosition::SIDE_RIGHT);
    let unaccounted = input.mask() & !output.mask();
    let missing = |position: ChannelPosition| unaccounted & position.bit() != 0;
    let stereo = ChannelPosition::FRONT_LEFT.bit() | ChannelPosition::FRONT_RIGHT.bit();
    if missing(ChannelPosition::FRONT_CENTER) {
        if output.subset(stereo) != stereo {
            return None;
        }
        let gain = if input.subset(stereo) != 0 {
            MIX_LEVEL
        } else {
            FRAC_1_SQRT_2
        };
        add(
            named,
            ChannelPosition::FRONT_LEFT,
            ChannelPosition::FRONT_CENTER,
            gain,
        );
        add(
            named,
            ChannelPosition::FRONT_RIGHT,
            ChannelPosition::FRONT_CENTER,
            gain,
        );
    }
    if unaccounted & stereo != 0 {
        if !output.contains(ChannelPosition::FRONT_CENTER) {
            return None;
        }
        add(
            named,
            ChannelPosition::FRONT_CENTER,
            ChannelPosition::FRONT_LEFT,
            FRAC_1_SQRT_2,
        );
        add(
            named,
            ChannelPosition::FRONT_CENTER,
            ChannelPosition::FRONT_RIGHT,
            FRAC_1_SQRT_2,
        );
        if input.contains(ChannelPosition::FRONT_CENTER) {
            named[ChannelPosition::FRONT_CENTER.0 as usize]
                [ChannelPosition::FRONT_CENTER.0 as usize] = MIX_LEVEL * SQRT_2;
        }
    }
    if missing(ChannelPosition::BACK_CENTER) {
        if output.contains(ChannelPosition::BACK_LEFT) {
            add(
                named,
                ChannelPosition::BACK_LEFT,
                ChannelPosition::BACK_CENTER,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::BACK_RIGHT,
                ChannelPosition::BACK_CENTER,
                FRAC_1_SQRT_2,
            );
        } else if output.contains(ChannelPosition::SIDE_LEFT) {
            add(
                named,
                ChannelPosition::SIDE_LEFT,
                ChannelPosition::BACK_CENTER,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::SIDE_RIGHT,
                ChannelPosition::BACK_CENTER,
                FRAC_1_SQRT_2,
            );
        } else if output.contains(ChannelPosition::FRONT_LEFT) {
            add(
                named,
                ChannelPosition::FRONT_LEFT,
                ChannelPosition::BACK_CENTER,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::FRONT_RIGHT,
                ChannelPosition::BACK_CENTER,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
        } else if output.contains(ChannelPosition::FRONT_CENTER) {
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::BACK_CENTER,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
        } else {
            return None;
        }
    }
    if missing(ChannelPosition::BACK_LEFT) {
        if output.contains(ChannelPosition::BACK_CENTER) {
            add(
                named,
                ChannelPosition::BACK_CENTER,
                ChannelPosition::BACK_LEFT,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::BACK_CENTER,
                ChannelPosition::BACK_RIGHT,
                FRAC_1_SQRT_2,
            );
        } else if output.contains(ChannelPosition::SIDE_LEFT) {
            let gain = if input.contains(ChannelPosition::SIDE_LEFT) {
                FRAC_1_SQRT_2
            } else {
                1.0
            };
            add_pair(named, side, back, gain);
        } else if output.contains(ChannelPosition::FRONT_LEFT) {
            add_pair(named, front, back, MIX_LEVEL);
        } else if output.contains(ChannelPosition::FRONT_CENTER) {
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::BACK_LEFT,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::BACK_RIGHT,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
        } else {
            return None;
        }
    }
    if missing(ChannelPosition::SIDE_LEFT) {
        if output.contains(ChannelPosition::BACK_LEFT) {
            let gain = if input.contains(ChannelPosition::BACK_LEFT) {
                FRAC_1_SQRT_2
            } else {
                1.0
            };
            add_pair(named, back, side, gain);
        } else if output.contains(ChannelPosition::BACK_CENTER) {
            add(
                named,
                ChannelPosition::BACK_CENTER,
                ChannelPosition::SIDE_LEFT,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::BACK_CENTER,
                ChannelPosition::SIDE_RIGHT,
                FRAC_1_SQRT_2,
            );
        } else if output.contains(ChannelPosition::FRONT_LEFT) {
            add_pair(named, front, side, MIX_LEVEL);
        } else if output.contains(ChannelPosition::FRONT_CENTER) {
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::SIDE_LEFT,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::SIDE_RIGHT,
                MIX_LEVEL * FRAC_1_SQRT_2,
            );
        } else {
            return None;
        }
    }
    if missing(ChannelPosition::FRONT_LEFT_OF_CENTER) {
        let of_centre = pair(
            ChannelPosition::FRONT_LEFT_OF_CENTER,
            ChannelPosition::FRONT_RIGHT_OF_CENTER,
        );
        if output.contains(ChannelPosition::FRONT_LEFT) {
            add_pair(named, front, of_centre, 1.0);
        } else if output.contains(ChannelPosition::FRONT_CENTER) {
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::FRONT_LEFT_OF_CENTER,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::FRONT_RIGHT_OF_CENTER,
                FRAC_1_SQRT_2,
            );
        } else {
            return None;
        }
    }
    if missing(ChannelPosition::TOP_FRONT_LEFT) {
        let top = pair(
            ChannelPosition::TOP_FRONT_LEFT,
            ChannelPosition::TOP_FRONT_RIGHT,
        );
        if output.contains(ChannelPosition::TOP_FRONT_CENTER) {
            add(
                named,
                ChannelPosition::TOP_FRONT_CENTER,
                ChannelPosition::TOP_FRONT_LEFT,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::TOP_FRONT_CENTER,
                ChannelPosition::TOP_FRONT_RIGHT,
                FRAC_1_SQRT_2,
            );
            if input.contains(ChannelPosition::TOP_FRONT_CENTER) {
                named[ChannelPosition::TOP_FRONT_CENTER.0 as usize]
                    [ChannelPosition::TOP_FRONT_CENTER.0 as usize] = MIX_LEVEL * SQRT_2;
            }
        } else if output.contains(ChannelPosition::FRONT_LEFT) {
            let gain = if input.contains(ChannelPosition::FRONT_LEFT) {
                FRAC_1_SQRT_2
            } else {
                1.0
            };
            add_pair(named, front, top, gain);
        } else if output.contains(ChannelPosition::FRONT_CENTER) {
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::TOP_FRONT_LEFT,
                FRAC_1_SQRT_2,
            );
            add(
                named,
                ChannelPosition::FRONT_CENTER,
                ChannelPosition::TOP_FRONT_RIGHT,
                FRAC_1_SQRT_2,
            );
        } else {
            return None;
        }
    }
    // The LFE's level is 0 by default: its gains are added as zeros.
    if missing(ChannelPosition::LOW_FREQUENCY)
        && !output.contains(ChannelPosition::FRONT_CENTER)
        && !output.contains(ChannelPosition::FRONT_LEFT)
    {
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::ChannelLayout;
    use super::MIX_LEVEL;
    use super::MixMatrix;
    use super::SampleType;

    fn layout(name: &str) -> ChannelLayout {
        ChannelLayout::from_name(name).expect("named")
    }

    #[test]
    fn five_one_to_stereo() {
        let matrix = MixMatrix::rematrix(layout("5.1"), ChannelLayout::STEREO, SampleType::Float)
            .expect("mixes");
        // FL FR FC LFE BL BR.
        let left: Vec<f64> = (0..6).map(|input| matrix.gain(0, input)).collect();
        assert_eq!(left, vec![1.0, 0.0, MIX_LEVEL, 0.0, MIX_LEVEL, 0.0]);
        let integer =
            MixMatrix::rematrix(layout("5.1"), ChannelLayout::STEREO, SampleType::Integer)
                .expect("mixes");
        let total = 1.0 + 2.0 * MIX_LEVEL;
        assert!(
            (integer.gain(0, 0) - 1.0 / total).abs() < 1e-12,
            "normalised"
        );
    }

    #[test]
    fn stereo_to_mono_and_back() {
        let down = MixMatrix::rematrix(
            ChannelLayout::STEREO,
            ChannelLayout::MONO,
            SampleType::Float,
        )
        .expect("mixes");
        assert_eq!(down.gain(0, 0), std::f64::consts::FRAC_1_SQRT_2);
        let up = MixMatrix::rematrix(
            ChannelLayout::MONO,
            ChannelLayout::STEREO,
            SampleType::Float,
        )
        .expect("mixes");
        assert_eq!(up.gain(1, 0), std::f64::consts::FRAC_1_SQRT_2);
    }

    #[test]
    fn refused_layouts() {
        let one_sided = ChannelLayout::from_mask(0b1_0000_0011);
        assert!(
            MixMatrix::try_new(ChannelLayout::STEREO, ChannelLayout::STEREO, vec![1.0; 3])
                .is_none()
        );
        assert!(
            MixMatrix::rematrix(layout("22.2"), ChannelLayout::STEREO, SampleType::Float).is_none(),
            "22.2 stays with ffmpeg"
        );
        assert!(MixMatrix::rematrix(one_sided, ChannelLayout::STEREO, SampleType::Float).is_some());
        let lone_side = ChannelLayout::from_mask(0b10_0000_0011);
        assert!(MixMatrix::rematrix(lone_side, ChannelLayout::STEREO, SampleType::Float).is_none());
    }
}
