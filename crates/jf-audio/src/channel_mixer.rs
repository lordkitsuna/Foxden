//! `ChannelMixer`: the channel steps of ffmpeg's audio chain as Jellyfin
//! runs it (`-af pan=…,volume=…` then `-ac`): matrices and volumes in
//! order, in f32 as swresample and the `volume` filter compute them on
//! float audio, so the result is bit-exact with jellyfin-ffmpeg's.

use crate::audio_spec::AudioSpec;
use crate::channel_layout::ChannelLayout;
use crate::mix_matrix::MixMatrix;
use crate::pcm_buffer::PcmBuffer;

/// One step of the mix.
#[derive(Debug, Clone, PartialEq)]
pub enum MixStep {
    /// A matrix (a `pan` filter or the `-ac` rematrix).
    Matrix(MixMatrix),
    /// Every sample scaled (the `volume` filter).
    Volume(f64),
}

/// A matrix as swresample mixes floats: for each output, its inputs
/// with a gain other than zero, in input order, gains in f32; or one of
/// its special cases.
#[derive(Debug, Clone, PartialEq)]
struct FloatMatrix {
    inputs: usize,
    rows: Vec<Vec<Tap>>,
    order: SumOrder,
    /// Every gain, row by row (for the special cases).
    gains: Vec<f32>,
}

/// How swresample sums an output (`get_mix_any_func_float`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SumOrder {
    /// The inputs in order (`swri_rematrix`'s loop, `copy_float`,
    /// `sum2_float`).
    InputOrder,
    /// `mix6to2`: 5.1 to stereo with the centre and LFE shared.
    SixToTwo,
    /// `mix8to2`: 7.1 to stereo likewise.
    EightToTwo,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Tap {
    input: usize,
    gain: f32,
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Matrix(FloatMatrix),
    Volume(f32),
}

/// Mixes interleaved audio through its steps.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelMixer {
    input_channels: usize,
    stages: Vec<Stage>,
}

impl ChannelMixer {
    /// A mixer from `input_channels` through `steps`; none when a
    /// matrix does not take the channels the step before gives.
    #[must_use]
    pub fn try_new(input_channels: usize, steps: Vec<MixStep>) -> Option<Self> {
        let mut channels = input_channels;
        let mut stages = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                MixStep::Matrix(matrix) => {
                    if matrix.inputs() != channels {
                        return None;
                    }
                    channels = matrix.outputs();
                    stages.push(Stage::Matrix(FloatMatrix::from_matrix(&matrix)));
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "the volume filter's float factor"
                )]
                MixStep::Volume(factor) => stages.push(Stage::Volume(factor as f32)),
            }
        }
        Some(Self {
            input_channels,
            stages,
        })
    }

    /// The channels the mix gives.
    #[must_use]
    pub fn output_channels(&self) -> usize {
        let mut channels = self.input_channels;
        for stage in &self.stages {
            if let Stage::Matrix(matrix) = stage {
                channels = matrix.rows.len();
            }
        }
        channels
    }

    /// Whether the mix changes nothing.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.stages.is_empty()
    }

    /// `pcm` mixed; its channel count must be the mixer's input count.
    ///
    /// # Panics
    /// When it is not (a caller's bug).
    #[must_use]
    pub fn mix(&self, pcm: &PcmBuffer) -> PcmBuffer {
        let spec = pcm.spec();
        assert_eq!(
            usize::from(spec.channels),
            self.input_channels,
            "the mixer's input channels"
        );
        let mut channels = self.input_channels;
        let mut samples = pcm.samples().to_vec();
        for stage in &self.stages {
            match stage {
                Stage::Volume(factor) => {
                    for sample in &mut samples {
                        *sample *= factor;
                    }
                }
                Stage::Matrix(matrix) => {
                    samples = matrix.apply(&samples, channels);
                    channels = matrix.rows.len();
                }
            }
        }
        let channels = u16::try_from(channels).expect("a matrix has few outputs");
        PcmBuffer::from_interleaved(AudioSpec::new(spec.sample_rate, channels), samples)
    }
}

impl FloatMatrix {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "swresample's matrix_flt is the double matrix in float"
    )]
    fn from_matrix(matrix: &MixMatrix) -> Self {
        let mut gains = Vec::with_capacity(matrix.inputs() * matrix.outputs());
        for output in 0..matrix.outputs() {
            for input in 0..matrix.inputs() {
                gains.push(matrix.gain(output, input) as f32);
            }
        }
        let mut rows = Vec::with_capacity(matrix.outputs());
        for output in 0..matrix.outputs() {
            let mut taps = Vec::new();
            for input in 0..matrix.inputs() {
                let gain = matrix.gain(output, input);
                if gain != 0.0 {
                    taps.push(Tap {
                        input,
                        gain: gain as f32,
                    });
                }
            }
            rows.push(taps);
        }
        Self {
            inputs: matrix.inputs(),
            rows,
            order: sum_order(matrix),
            gains,
        }
    }

    /// Interleaved `samples` of `self.inputs` channels mixed.
    fn apply(&self, samples: &[f32], channels: usize) -> Vec<f32> {
        debug_assert_eq!(channels, self.inputs, "checked when made");
        let frames = samples.len() / channels;
        let mut mixed = Vec::with_capacity(frames * self.rows.len());
        let gain = |output: usize, input: usize| self.gains[output * channels + input];
        if self.order != SumOrder::InputOrder {
            for frame in samples.chunks_exact(channels) {
                let shared = frame[2] * gain(0, 2) + frame[3] * gain(0, 3);
                let mut left = shared + frame[0] * gain(0, 0) + frame[4] * gain(0, 4);
                let mut right = shared + frame[1] * gain(1, 1) + frame[5] * gain(1, 5);
                if self.order == SumOrder::EightToTwo {
                    left += frame[6] * gain(0, 6);
                    right += frame[7] * gain(1, 7);
                }
                mixed.extend([left, right]);
            }
            return mixed;
        }
        for frame in samples.chunks_exact(channels) {
            for taps in &self.rows {
                let mut value = 0.0_f32;
                for tap in taps {
                    value += frame[tap.input] * tap.gain;
                }
                mixed.push(value);
            }
        }
        mixed
    }
}

/// swresample's choice for `matrix` (its layouts compared exactly).
fn sum_order(matrix: &MixMatrix) -> SumOrder {
    let layout = |name| ChannelLayout::from_name(name).expect("a named layout");
    let input = matrix.input_layout();
    let six = input == layout("5.1") || input == layout("5.1(side)");
    let eight = input == layout("7.1");
    if matrix.output_layout() != ChannelLayout::STEREO || !(six || eight) {
        return SumOrder::InputOrder;
    }
    let gain = |row, column| matrix.gain(row, column);
    #[expect(clippy::float_cmp, reason = "swresample compares them exactly")]
    let symmetric = gain(0, 2) == gain(1, 2)
        && gain(0, 3) == gain(1, 3)
        && gain(0, 1) == 0.0
        && gain(0, 5) == 0.0
        && gain(1, 0) == 0.0
        && gain(1, 4) == 0.0;
    if !symmetric {
        return SumOrder::InputOrder;
    }
    if six {
        return SumOrder::SixToTwo;
    }
    if gain(0, 7) == 0.0 && gain(1, 6) == 0.0 {
        return SumOrder::EightToTwo;
    }
    SumOrder::InputOrder
}

#[cfg(test)]
mod tests {
    use super::ChannelMixer;
    use super::MixStep;
    use crate::audio_spec::AudioSpec;
    use crate::channel_layout::ChannelLayout;
    use crate::mix_matrix::MixMatrix;
    use crate::mix_matrix::SampleType;
    use crate::pcm_buffer::PcmBuffer;

    #[test]
    fn matrices_and_volumes_in_order() {
        let stereo = ChannelLayout::STEREO;
        let swap = MixMatrix::try_new(stereo, stereo, vec![0.0, 1.0, 1.0, 0.0]).expect("a matrix");
        let to_mono = MixMatrix::rematrix(
            ChannelLayout::STEREO,
            ChannelLayout::MONO,
            SampleType::Float,
        )
        .expect("a matrix");
        let mixer = ChannelMixer::try_new(
            2,
            vec![
                MixStep::Matrix(swap),
                MixStep::Volume(2.0),
                MixStep::Matrix(to_mono),
            ],
        )
        .expect("chains");
        assert_eq!(mixer.output_channels(), 1);
        let pcm = PcmBuffer::from_interleaved(AudioSpec::new(48_000, 2), vec![0.25, 0.5, 0.0, 1.0]);
        let mixed = mixer.mix(&pcm);
        assert_eq!(mixed.spec(), AudioSpec::new(48_000, 1));
        let gain = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(mixed.samples(), &[0.5 * gain + 1.0 * gain, 2.0 * gain]);
        let three = ChannelLayout::from_name("3.0").expect("named");
        let wrong = MixMatrix::try_new(three, stereo, vec![1.0; 6]).expect("a matrix");
        assert!(ChannelMixer::try_new(2, vec![MixStep::Matrix(wrong)]).is_none());
    }
}
