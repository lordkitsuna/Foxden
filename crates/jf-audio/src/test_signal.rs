//! The encoder harness's input (ADR 0040): tones that differ per channel,
//! a sweep and quiet noise, so every channel and most of the spectrum
//! carry something; on the 16-bit grid, so a lossless round trip can be
//! bit-exact. In layouts of six channels or more the fourth is the LFE
//! (ffmpeg's order) and carries only low tones, as lossy encoders cut
//! everything above about 120 Hz there.

use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// `frames` frames of the test signal in `spec`'s shape. The same inputs
/// always give the same samples.
#[must_use]
pub fn test_signal(spec: AudioSpec, frames: usize) -> PcmBuffer {
    let channels = usize::from(spec.channels);
    let rate = f64::from(spec.sample_rate);
    let mut noise = NoiseSource { state: 0x2545_F491 };
    let mut samples = Vec::with_capacity(frames * channels);
    for frame in 0..frames {
        #[expect(clippy::cast_precision_loss, reason = "frame counts of a few seconds")]
        let time = frame as f64 / rate;
        // A sweep from 50 Hz up to a third of the rate over each second.
        let sweep_top = rate / 3.0;
        let phase = 50.0 * time + (sweep_top - 50.0) * (time.fract() * time.fract()) / 2.0;
        let sweep = 0.1 * (std::f64::consts::TAU * phase).sin();
        for channel in 0..channels {
            if channels >= 6 && channel == 3 {
                let low = 0.3 * (std::f64::consts::TAU * 50.0 * time).sin()
                    + 0.15 * (std::f64::consts::TAU * 80.0 * time).sin();
                samples.push(on_16_bit_grid(low));
                continue;
            }
            #[expect(clippy::cast_precision_loss, reason = "a handful of channels")]
            let pitch = 220.0 * (1.0 + channel as f64 * 0.37);
            let tone = 0.3 * (std::f64::consts::TAU * pitch * time).sin()
                + 0.15 * (std::f64::consts::TAU * pitch * 2.5 * time).sin();
            let value = tone + sweep + 0.02 * noise.next_sample();
            samples.push(on_16_bit_grid(value));
        }
    }
    PcmBuffer::from_interleaved(spec, samples)
}

/// `value` rounded to the nearest 16-bit step, as a float sample.
fn on_16_bit_grid(value: f64) -> f32 {
    let steps = (value * 32_768.0).round().clamp(-32_768.0, 32_767.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "within i16 after the clamp"
    )]
    let step = steps as i16;
    f32::from(step) / 32_768.0
}

/// A small linear congruential generator: deterministic noise.
struct NoiseSource {
    state: u32,
}

impl NoiseSource {
    /// A value in [-1, 1).
    fn next_sample(&mut self) -> f64 {
        self.state = self
            .state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        f64::from(self.state) / 2_147_483_648.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_deterministic_and_on_the_grid() {
        let spec = AudioSpec::new(48_000, 6);
        let first = test_signal(spec, 4800);
        assert_eq!(first, test_signal(spec, 4800), "same inputs, same samples");
        for sample in first.samples() {
            let steps = sample * 32_768.0;
            assert!(
                (steps - steps.round()).abs() < f32::EPSILON,
                "{sample} off the grid"
            );
            assert!(sample.abs() < 1.0, "{sample} clips");
        }
        let left = (0..4800).map(|frame| first.sample(frame, 0));
        let right = (0..4800).map(|frame| first.sample(frame, 1));
        assert!(left.ne(right), "channels differ");
    }
}
