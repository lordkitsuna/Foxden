//! The encoder harness's input (ADR 0040): tones that differ per channel,
//! a sweep and quiet noise, so every channel and most of the spectrum
//! carry something; on the 16-bit grid, so a lossless round trip can be
//! bit-exact. In layouts of six channels or more the fourth is the LFE
//! (ffmpeg's order) and carries only low tones, as lossy encoders cut
//! everything above about 120 Hz there. `TestSignal::Transients` is the
//! harder input for lossy encoders: sharp attacks after quiet passages,
//! where block switching and pre-echo show.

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

/// The signals the encoder harness runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestSignal {
    /// `test_signal`: steady tones, a sweep and quiet noise.
    Tones,
    /// Struck notes (three partials, an instant attack, a 30 ms decay)
    /// every quarter second over a quiet tone, staggered per channel.
    /// Tonal, so lossy encoders code them as waveforms and the SNR
    /// means something (noise bursts they code as noise).
    Transients,
}

impl TestSignal {
    /// `frames` frames of the signal in `spec`'s shape.
    #[must_use]
    pub fn generate(self, spec: AudioSpec, frames: usize) -> PcmBuffer {
        match self {
            Self::Tones => test_signal(spec, frames),
            Self::Transients => transients(spec, frames),
        }
    }

    /// Its name in the status file.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Tones => "tones",
            Self::Transients => "transients",
        }
    }
}

/// `TestSignal::Transients`.
fn transients(spec: AudioSpec, frames: usize) -> PcmBuffer {
    let channels = usize::from(spec.channels);
    let rate = f64::from(spec.sample_rate);
    let period = usize::try_from(spec.sample_rate / 4)
        .unwrap_or(usize::MAX)
        .max(1);
    let mut samples = Vec::with_capacity(frames * channels);
    for frame in 0..frames {
        #[expect(clippy::cast_precision_loss, reason = "frame counts of a few seconds")]
        let time = frame as f64 / rate;
        for channel in 0..channels {
            let stagger = channel * period / 8;
            let since_onset = (frame + period - stagger % period) % period;
            #[expect(clippy::cast_precision_loss, reason = "under a second of frames")]
            let envelope = 0.6 * (-(since_onset as f64 / rate) / 0.03).exp();
            let value = if channels >= 6 && channel == 3 {
                envelope * (std::f64::consts::TAU * 50.0 * time).sin()
            } else {
                #[expect(clippy::cast_precision_loss, reason = "a handful of channels")]
                let pitch = 330.0 * (1.0 + channel as f64 * 0.29);
                let partial = |ratio: f64| (std::f64::consts::TAU * pitch * ratio * time).sin();
                let note = 0.5 * partial(1.0) + 0.3 * partial(2.03) + 0.2 * partial(3.1);
                0.01 * partial(1.0) + envelope * note
            };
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
