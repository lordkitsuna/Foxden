//! How close a candidate signal is to a reference (ADR 0040): the shift
//! that lines them up best, the signal-to-noise ratio of each channel and
//! of the worst block, bit-exactness and the length difference.

use crate::audio_error::AudioError;
use crate::pcm_buffer::PcmBuffer;

/// Frames of the reference the lag search looks at, from its first
/// audible frame.
const LAG_WINDOW: usize = 8192;

/// Below this a mono sample counts as silence when finding where the
/// lag search starts.
const AUDIBLE: f64 = 1e-4;

/// Frames per block of the per-block SNR: one AAC frame, so damage to
/// a single codec frame stands out.
const BLOCK: usize = 1024;

/// Blocks whose mean square is below this (about -60 dBFS) carry too
/// little to measure and are left out of the worst block.
const QUIET_BLOCK: f64 = 1e-6;

/// The result of `compare`.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalComparison {
    /// Frames the candidate runs late: candidate frame `i + lag` lines up
    /// with reference frame `i`.
    pub lag: i64,
    /// Each channel's signal-to-noise ratio in dB over the frames the two
    /// share at that lag; infinite when they are equal there.
    pub channel_snr_db: Vec<f64>,
    /// The lowest SNR of any channel in any block of `BLOCK` reference
    /// frames that is not quiet: what an average over the whole signal
    /// hides, such as one damaged frame.
    pub worst_block_snr_db: f64,
    /// Same length, no lag, every sample equal.
    pub bit_exact: bool,
    /// Candidate frames minus reference frames.
    pub frame_difference: i64,
    /// Frames the SNR was measured over.
    pub compared_frames: usize,
}

impl SignalComparison {
    /// The worst channel's SNR.
    #[must_use]
    pub fn min_snr_db(&self) -> f64 {
        self.channel_snr_db
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
    }
}

/// Compares `candidate` with `reference`, trying lags up to `max_lag`
/// frames either way.
///
/// # Errors
///
/// `AudioError::ShapeMismatch` when the two differ in rate or channels.
pub fn compare(
    reference: &PcmBuffer,
    candidate: &PcmBuffer,
    max_lag: usize,
) -> Result<SignalComparison, AudioError> {
    if reference.spec() != candidate.spec() {
        return Err(AudioError::ShapeMismatch {
            reference: reference.spec(),
            candidate: candidate.spec(),
        });
    }
    let lag = best_lag(reference, candidate, max_lag);
    let channels = usize::from(reference.spec().channels);
    let mut signal = vec![0.0_f64; channels];
    let mut noise = vec![0.0_f64; channels];
    let blocks = reference.frame_count().div_ceil(BLOCK);
    let mut block_signal = vec![0.0_f64; blocks * channels];
    let mut block_noise = vec![0.0_f64; blocks * channels];
    let mut block_frames = vec![0_usize; blocks];
    let mut compared_frames = 0;
    let mut all_equal = true;
    for frame in 0..reference.frame_count() {
        let Some(other) = shifted(frame, lag, candidate.frame_count()) else {
            continue;
        };
        compared_frames += 1;
        let block = frame / BLOCK;
        block_frames[block] += 1;
        for channel in 0..channels {
            let wanted = f64::from(reference.sample(frame, channel));
            let got = f64::from(candidate.sample(other, channel));
            all_equal &= wanted == got;
            let error = (wanted - got).powi(2);
            signal[channel] += wanted.powi(2);
            noise[channel] += error;
            block_signal[block * channels + channel] += wanted.powi(2);
            block_noise[block * channels + channel] += error;
        }
    }
    let mut worst_block_snr_db = f64::INFINITY;
    for (block, frames) in block_frames.iter().enumerate() {
        for channel in 0..channels {
            let slot = block * channels + channel;
            #[expect(clippy::cast_precision_loss, reason = "a block of frames")]
            let loud = *frames > 0 && block_signal[slot] / *frames as f64 >= QUIET_BLOCK;
            if loud {
                worst_block_snr_db =
                    worst_block_snr_db.min(snr_db(block_signal[slot], block_noise[slot]));
            }
        }
    }
    let frame_difference = frame_count(candidate) - frame_count(reference);
    let channel_snr_db = signal
        .iter()
        .zip(&noise)
        .map(|(signal, noise)| snr_db(*signal, *noise))
        .collect();
    Ok(SignalComparison {
        lag,
        channel_snr_db,
        worst_block_snr_db,
        bit_exact: all_equal && lag == 0 && frame_difference == 0,
        frame_difference,
        compared_frames,
    })
}

/// The lag with the least mean squared difference of the channel sums
/// over `LAG_WINDOW` frames from the reference's first audible frame;
/// the smaller lag wins a tie.
fn best_lag(reference: &PcmBuffer, candidate: &PcmBuffer, max_lag: usize) -> i64 {
    let reference_mono = mono(reference);
    let candidate_mono = mono(candidate);
    let start = reference_mono
        .iter()
        .position(|sample| sample.abs() > AUDIBLE)
        .unwrap_or(0);
    let end = (start + LAG_WINDOW).min(reference_mono.len());
    let window = &reference_mono[start..end];
    let max_lag = i64::try_from(max_lag).unwrap_or(i64::MAX);
    let mut lag_found = 0;
    let mut least_error = mean_squared_difference(window, start, &candidate_mono, 0);
    for distance in 1..=max_lag {
        for lag in [distance, -distance] {
            let error = mean_squared_difference(window, start, &candidate_mono, lag);
            if error < least_error {
                lag_found = lag;
                least_error = error;
            }
        }
    }
    lag_found
}

/// The mean squared difference of `window` (starting at reference frame
/// `start`) and `candidate` shifted by `lag`, over the frames both have;
/// infinite when fewer than half the window overlaps.
fn mean_squared_difference(window: &[f64], start: usize, candidate: &[f64], lag: i64) -> f64 {
    let mut total = 0.0;
    let mut count = 0_usize;
    for (offset, wanted) in window.iter().enumerate() {
        if let Some(other) = shifted(start + offset, lag, candidate.len()) {
            total += (wanted - candidate[other]).powi(2);
            count += 1;
        }
    }
    if count == 0 || count * 2 < window.len() {
        return f64::INFINITY;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a window of a few thousand frames"
    )]
    let count = count as f64;
    total / count
}

/// Reference frame `frame` moved by `lag`, if the candidate has it.
fn shifted(frame: usize, lag: i64, candidate_frames: usize) -> Option<usize> {
    let moved = i64::try_from(frame).ok()?.checked_add(lag)?;
    let moved = usize::try_from(moved).ok()?;
    (moved < candidate_frames).then_some(moved)
}

/// The sum of each frame's channels.
fn mono(buffer: &PcmBuffer) -> Vec<f64> {
    let channels = usize::from(buffer.spec().channels);
    let mut sums = Vec::with_capacity(buffer.frame_count());
    for frame in buffer.samples().chunks_exact(channels) {
        sums.push(frame.iter().map(|sample| f64::from(*sample)).sum());
    }
    sums
}

fn frame_count(buffer: &PcmBuffer) -> i64 {
    i64::try_from(buffer.frame_count()).unwrap_or(i64::MAX)
}

fn snr_db(signal: f64, noise: f64) -> f64 {
    if noise == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (signal / noise).log10()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_spec::AudioSpec;

    /// A stereo signal: a 440 Hz sine on the left, 1 kHz on the right,
    /// starting after `silence` frames.
    fn tones(frames: usize, silence: usize) -> PcmBuffer {
        let mut samples = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            #[expect(clippy::cast_precision_loss, reason = "small test indexes")]
            let time = frame as f32 / 48000.0;
            let on = if frame < silence { 0.0 } else { 0.5 };
            samples.push(on * (std::f32::consts::TAU * 440.0 * time).sin());
            samples.push(on * (std::f32::consts::TAU * 1000.0 * time).sin());
        }
        PcmBuffer::from_interleaved(AudioSpec::new(48000, 2), samples)
    }

    /// `buffer` with `frames` frames of silence in front.
    fn delayed(buffer: &PcmBuffer, frames: usize) -> PcmBuffer {
        let mut samples = vec![0.0; frames * 2];
        samples.extend_from_slice(buffer.samples());
        PcmBuffer::from_interleaved(buffer.spec(), samples)
    }

    #[test]
    fn equal_signals_are_bit_exact() {
        let reference = tones(4800, 0);
        let result = compare(&reference, &reference.clone(), 64).expect("same shape");
        assert!(result.bit_exact, "{result:?}");
        assert_eq!(result.min_snr_db(), f64::INFINITY);
        assert_eq!(result.compared_frames, 4800);
    }

    #[test]
    fn one_damaged_block_stands_out() {
        let reference = tones(48_000, 0);
        let mut samples = reference.samples().to_vec();
        for sample in &mut samples[20_000 * 2..20_100 * 2] {
            *sample = 0.0;
        }
        let candidate = PcmBuffer::from_interleaved(reference.spec(), samples);
        let result = compare(&reference, &candidate, 0).expect("same shape");
        assert!(result.min_snr_db() > 15.0, "{result:?}");
        assert!(result.worst_block_snr_db < 12.0, "{result:?}");
    }

    #[test]
    fn finds_a_delay() {
        let reference = tones(4800, 100);
        let candidate = delayed(&reference, 37);
        let result = compare(&reference, &candidate, 64).expect("same shape");
        assert_eq!(result.lag, 37);
        assert_eq!(result.frame_difference, 37);
        assert!(!result.bit_exact, "a delay is not bit-exact");
        assert_eq!(result.min_snr_db(), f64::INFINITY);
    }

    #[test]
    fn finds_an_early_start() {
        let reference = delayed(&tones(4800, 0), 20);
        let candidate = tones(4800, 0);
        let result = compare(&reference, &candidate, 64).expect("same shape");
        assert_eq!(result.lag, -20);
    }

    #[test]
    fn measures_noise_per_channel() {
        let reference = tones(4800, 0);
        let mut noisy = reference.samples().to_vec();
        // Left: an error of ±0.0005 against a sine of amplitude 0.5,
        // powers 2.5e-7 and 0.125: 10 * log10(5e5), about 57 dB.
        for (index, sample) in noisy.iter_mut().enumerate().step_by(2) {
            *sample += if index % 4 == 0 { 0.0005 } else { -0.0005 };
        }
        let candidate = PcmBuffer::from_interleaved(reference.spec(), noisy);
        let result = compare(&reference, &candidate, 8).expect("same shape");
        assert_eq!(result.lag, 0);
        let left = result.channel_snr_db[0];
        assert!((left - 57.0).abs() < 0.2, "left SNR {left}");
        assert_eq!(result.channel_snr_db[1], f64::INFINITY);
        assert!(
            (result.min_snr_db() - left).abs() < f64::EPSILON,
            "worst is left"
        );
    }

    #[test]
    fn refuses_different_shapes() {
        let reference = tones(480, 0);
        let mono = PcmBuffer::from_interleaved(AudioSpec::new(48000, 1), vec![0.0; 480]);
        assert!(matches!(
            compare(&reference, &mono, 8),
            Err(AudioError::ShapeMismatch { .. })
        ));
    }
}
