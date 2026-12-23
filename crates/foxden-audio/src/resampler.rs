//! `Resampler`: sample-rate conversion as ffmpeg's `-ar` does it with
//! swresample's defaults (`resample.c`, `resample_template.c`): a
//! Kaiser-windowed sinc (beta 9) of 32 taps at the cutoff (0.97 of the
//! lower Nyquist rate, more taps when downsampling), 1024 phases or the
//! exact ratio's numerator when smaller, linear interpolation between
//! phases when the ratio needs it; the history before the first sample
//! mirrored from the start and the end padded with its own reflection.
//! Computed in f32 as swresample's C code computes it (its x86 SIMD sums
//! in another order, so results differ in the last bits).

use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// swresample's `filter_size`.
const FILTER_SIZE: f64 = 32.0;
/// swresample's `phase_shift`: 1024 phases.
const PHASE_COUNT: i64 = 1 << 10;
/// The default cutoff.
const CUTOFF: f64 = 0.97;
/// The Kaiser window's beta.
const KAISER_BETA: f64 = 9.0;
/// `INT32_MAX / 2`, the bound of the increments' reduction.
const INCREMENT_LIMIT: i64 = (i32::MAX / 2) as i64;

/// Converts one stream's rate.
#[derive(Debug, Clone)]
pub struct Resampler {
    channels: usize,
    output_rate: u32,
    filter: FilterBank,
    /// `src_incr`, `dst_incr / src_incr` and its remainder.
    source_increment: i64,
    step_whole: i64,
    step_remainder: i64,
    /// Whether outputs between phases interpolate (`linear`, when the
    /// ratio is not exact).
    interpolates: bool,
    /// Per channel: the samples still needed, the mirrored history
    /// first once started.
    pending: Vec<Vec<f32>>,
    started: bool,
    /// The next output's first sample in `pending`, its phase and its
    /// fraction of a phase (`index`, `frac`).
    position: usize,
    phase: i64,
    fraction: i64,
}

/// The filter's phases (`filter_bank`): `phase_count + 1` rows of
/// `alloc` taps, the last row the first shifted by one tap, for the
/// interpolation from the last phase.
#[derive(Debug, Clone)]
struct FilterBank {
    taps: Vec<f32>,
    length: usize,
    alloc: usize,
    phase_count: i64,
}

impl Resampler {
    /// The highest rate resampled (768 kHz, the highest PCM rate in use).
    /// The filter's length grows with the ratio of the rates, and a rate
    /// comes from the file: 2^32 - 1 Hz to 48 kHz would build gigabytes of
    /// taps.
    pub const MAX_RATE: u32 = 768_000;

    /// A resampler of `channels` channels from `input_rate` to
    /// `output_rate`; none when either rate is zero or they are equal
    /// (ffmpeg does not resample then), or when either is above
    /// [`Self::MAX_RATE`] (callers refuse such a stream first).
    #[must_use]
    pub fn try_new(channels: u16, input_rate: u32, output_rate: u32) -> Option<Self> {
        if input_rate == 0 || output_rate == 0 || input_rate == output_rate || channels == 0 {
            return None;
        }
        if input_rate > Self::MAX_RATE || output_rate > Self::MAX_RATE {
            return None;
        }
        let factor = (f64::from(output_rate) * CUTOFF / f64::from(input_rate)).min(1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "swresample's (int)ceil of a small positive length"
        )]
        let mut length = ((FILTER_SIZE / factor).ceil() as usize).max(1);
        if length > 1 {
            length = length.next_multiple_of(2);
        }
        let divisor = gcd(i64::from(output_rate), i64::from(input_rate));
        let exact = i64::from(output_rate) / divisor;
        let phase_count = if exact <= PHASE_COUNT {
            exact
        } else {
            PHASE_COUNT
        };
        let filter = FilterBank::build(factor, length, phase_count);
        let Increments {
            source: mut source_increment,
            destination: mut destination_increment,
        } = Increments::reduced(i64::from(output_rate), i64::from(input_rate) * phase_count);
        while destination_increment < (1 << 20) && source_increment < (1 << 20) {
            destination_increment *= 2;
            source_increment *= 2;
        }
        let step_remainder = destination_increment % source_increment;
        Some(Self {
            channels: usize::from(channels),
            output_rate,
            filter,
            source_increment,
            step_whole: destination_increment / source_increment,
            step_remainder,
            interpolates: step_remainder != 0,
            pending: vec![Vec::new(); usize::from(channels)],
            started: false,
            position: 0,
            phase: 0,
            fraction: 0,
        })
    }

    /// The output for `pcm` so far (the filter's lookahead is held back
    /// until more comes or `finish`).
    ///
    /// # Panics
    /// When `pcm` has another channel count (a caller's bug).
    #[must_use]
    pub fn process(&mut self, pcm: &PcmBuffer) -> PcmBuffer {
        assert_eq!(
            usize::from(pcm.spec().channels),
            self.channels,
            "the resampler's channels"
        );
        for frame in pcm.samples().chunks_exact(self.channels) {
            for (channel, sample) in self.pending.iter_mut().zip(frame) {
                channel.push(*sample);
            }
        }
        if !self.started && !self.start() {
            return self.output(Vec::new());
        }
        let samples = self.run();
        self.output(samples)
    }

    /// The rest of the output, the end padded with its reflection
    /// (`resample_flush`). An input still shorter than the filter with
    /// the reflection gives nothing, as in swresample.
    #[must_use]
    pub fn finish(&mut self) -> PcmBuffer {
        let remaining = self.pending[0].len() - self.position;
        let reflection = remaining.min(self.filter.length).div_ceil(2);
        for channel in &mut self.pending {
            let end = channel.len();
            for offset in 0..reflection {
                channel.push(channel[end - 1 - offset]);
            }
        }
        if !self.started && !self.start() {
            return self.output(Vec::new());
        }
        let samples = self.run();
        self.output(samples)
    }

    /// `invert_initial_buffer`: once the filter's length and one more
    /// sample are in, the history is the start mirrored (sample 0 not
    /// repeated) and the first output is centred on sample 0.
    fn start(&mut self) -> bool {
        let length = self.filter.length;
        if self.pending[0].len() < length + 1 {
            return false;
        }
        for channel in &mut self.pending {
            let mut mirrored: Vec<f32> = (1..=length).rev().map(|offset| channel[offset]).collect();
            mirrored.append(channel);
            *channel = mirrored;
        }
        self.position = length - (length - 1) / 2;
        self.phase = 0;
        self.started = true;
        true
    }

    /// Every output whose filter fits in what is pending, interleaved;
    /// what is used up is dropped.
    fn run(&mut self) -> Vec<f32> {
        let length = self.filter.length;
        let available = self.pending[0].len();
        let mut samples = Vec::new();
        while self.position + length <= available {
            let row = usize::try_from(self.phase).expect("phases are positive");
            for channel in &self.pending {
                let window = &channel[self.position..self.position + length];
                let value = if self.interpolates {
                    let here = dot(window, self.filter.row(row));
                    let next = dot(window, self.filter.row(row + 1));
                    // `val += (v2 - val) * inv_src_incr * frac`: a float
                    // difference, then double arithmetic, then float.
                    #[expect(clippy::cast_precision_loss, reason = "as swresample")]
                    let step = f64::from(next - here)
                        * (1.0 / self.source_increment as f64)
                        * self.fraction as f64;
                    #[expect(clippy::cast_possible_truncation, reason = "a float sample")]
                    let value = (f64::from(here) + step) as f32;
                    value
                } else {
                    paired_dot(window, self.filter.row(row))
                };
                samples.push(value);
            }
            self.advance();
        }
        for channel in &mut self.pending {
            channel.drain(..self.position);
        }
        self.position = 0;
        samples
    }

    /// Moves to the next output's phase.
    fn advance(&mut self) {
        self.fraction += self.step_remainder;
        self.phase += self.step_whole;
        if self.fraction >= self.source_increment {
            self.fraction -= self.source_increment;
            self.phase += 1;
        }
        while self.phase >= self.filter.phase_count {
            self.position += 1;
            self.phase -= self.filter.phase_count;
        }
    }

    /// `samples`, interleaved, at the output rate.
    fn output(&self, samples: Vec<f32>) -> PcmBuffer {
        let channels = u16::try_from(self.channels).expect("made from a u16");
        PcmBuffer::from_interleaved(AudioSpec::new(self.output_rate, channels), samples)
    }
}

impl FilterBank {
    /// `build_filter` for the Kaiser window, then the extra row.
    fn build(factor: f64, length: usize, phase_count: i64) -> Self {
        let alloc = length.next_multiple_of(8);
        let phases = usize::try_from(phase_count).expect("a positive phase count");
        let mut taps = vec![0.0_f32; alloc * (phases + 1)];
        let mirrored = phases % 2 == 0;
        let computed = if mirrored { phases / 2 + 1 } else { phases };
        let center = (length - 1) / 2;
        #[expect(clippy::cast_precision_loss, reason = "small counts, as in C")]
        let length_float = length as f64;
        #[expect(clippy::cast_precision_loss, reason = "small counts, as in C")]
        let phases_float = phases as f64;
        let mut norm = 0.0;
        let mut row = vec![0.0_f64; length];
        for phase in 0..computed {
            #[expect(clippy::cast_precision_loss, reason = "small counts, as in C")]
            let phase_float = phase as f64;
            let mut sign_lut = if factor == 1.0 {
                let sign = if center & 1 == 1 { 1.0 } else { -1.0 };
                (std::f64::consts::PI * phase_float / phases_float).sin() * sign
            } else {
                0.0
            };
            for (tap, value) in row.iter_mut().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "small counts, as in C")]
                let offset = tap as f64 - center as f64;
                let x = std::f64::consts::PI * (offset - phase_float / phases_float) * factor;
                let y = windowed_sinc(x, sign_lut, factor, length_float);
                *value = y;
                sign_lut = -sign_lut;
                if phase == 0 {
                    norm += y;
                }
            }
            for (tap, value) in row.iter().enumerate() {
                #[expect(clippy::cast_possible_truncation, reason = "float taps")]
                let scaled = (value * 1.0 / norm) as f32;
                taps[phase * alloc + tap] = scaled;
            }
            if mirrored {
                for tap in 0..length {
                    taps[(phases - phase) * alloc + length - 1 - tap] = taps[phase * alloc + tap];
                }
            }
        }
        // The extra row: the first shifted right by one tap, its first
        // tap the first row's last allocated one.
        let last = phases * alloc;
        let first_row: Vec<f32> = taps[..alloc].to_vec();
        taps[last + 1..last + alloc].copy_from_slice(&first_row[..alloc - 1]);
        taps[last] = first_row[alloc - 1];
        Self {
            taps,
            length,
            alloc,
            phase_count,
        }
    }

    /// The taps of `phase`.
    fn row(&self, phase: usize) -> &[f32] {
        &self.taps[phase * self.alloc..phase * self.alloc + self.length]
    }
}

/// A tap of the Kaiser-windowed sinc at `x` (radians, scaled by
/// `factor`), for a filter of `length` taps; when not downsampling the
/// sine is `sine`, from `build_filter`'s table, as swresample takes it.
fn windowed_sinc(x: f64, sine: f64, factor: f64, length: f64) -> f64 {
    let sinc = if x == 0.0 {
        1.0
    } else if factor == 1.0 {
        sine / x
    } else {
        x.sin() / x
    };
    let w = 2.0 * x / (factor * length * std::f64::consts::PI);
    sinc * bessel_i0(KAISER_BETA * (1.0 - w * w).max(0.0).sqrt())
}

/// `resample_common`'s sum: even taps and odd taps apart, then added.
fn paired_dot(window: &[f32], taps: &[f32]) -> f32 {
    let mut even = 0.0_f32;
    let mut odd = 0.0_f32;
    let pairs = window.len() / 2;
    for pair in 0..pairs {
        even += window[2 * pair] * taps[2 * pair];
        odd += window[2 * pair + 1] * taps[2 * pair + 1];
    }
    if window.len() % 2 == 1 {
        even += window[window.len() - 1] * taps[window.len() - 1];
    }
    even + odd
}

/// `resample_linear`'s sum: the taps in order.
fn dot(window: &[f32], taps: &[f32]) -> f32 {
    let mut sum = 0.0_f32;
    for (sample, tap) in window.iter().zip(taps) {
        sum += sample * tap;
    }
    sum
}

/// `av_bessel_i0`: the modified Bessel function of the first kind of
/// order zero, by Blair and Edwards' rational approximations.
fn bessel_i0(x: f64) -> f64 {
    const P1: [f64; 15] = [
        -2.233_558_263_947_437_5e15,
        -5.505_036_967_301_843e14,
        -3.294_008_762_740_775e13,
        -8.492_510_124_711_416e11,
        -1.191_274_610_498_523_7e10,
        -1.031_306_670_873_798e8,
        -5.954_562_601_984_79e5,
        -2.412_519_587_604_19e3,
        -7.093_534_744_921_055,
        -1.545_397_779_178_685e-2,
        -2.517_264_467_068_897_5e-5,
        -3.051_722_645_045_107e-8,
        -2.684_344_857_346_848_3e-11,
        -1.598_222_667_565_318_5e-14,
        -5.248_786_662_794_57e-18,
    ];
    const Q1: [f64; 6] = [
        -2.233_558_263_947_437_5e15,
        7.885_869_256_675_1e12,
        -1.220_706_739_780_898e10,
        1.037_708_105_806_216_6e7,
        -4.852_756_017_996_277e3,
        1.0,
    ];
    const P2: [f64; 7] = [
        -2.221_026_223_330_657_3e-4,
        1.306_739_203_810_692_4e-2,
        -4.470_080_572_117_445e-1,
        5.567_451_837_124_076,
        -2.351_794_567_923_948e1,
        3.161_132_281_870_113e1,
        -9.609_002_196_865_618,
    ];
    const Q2: [f64; 8] = [
        -5.519_433_023_100_548e-4,
        3.254_769_759_481_962e-2,
        -1.115_175_918_874_131_3,
        1.398_259_535_389_285_2e1,
        -6.022_800_206_674_334e1,
        8.553_956_325_801_293e1,
        -3.144_669_027_513_549e1,
        1.0,
    ];
    if x == 0.0 {
        return 1.0;
    }
    let x = x.abs();
    if x <= 15.0 {
        let y = x * x;
        return polynomial(&P1, y) / polynomial(&Q1, y);
    }
    let y = 1.0 / x - 1.0 / 15.0;
    let ratio = polynomial(&P2, y) / polynomial(&Q2, y);
    x.exp() / x.sqrt() * ratio
}

/// `eval_poly`: Horner's rule from the highest coefficient.
fn polynomial(coefficients: &[f64], x: f64) -> f64 {
    let mut sum = coefficients[coefficients.len() - 1];
    for coefficient in coefficients[..coefficients.len() - 1].iter().rev() {
        sum *= x;
        sum += coefficient;
    }
    sum
}

/// The greatest common divisor.
fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a.abs()
}

/// swresample's `src_incr` and `dst_incr`.
struct Increments {
    source: i64,
    destination: i64,
}

impl Increments {
    /// `av_reduce` of `source / destination` within `INT32_MAX / 2`,
    /// which audio rates always are once reduced.
    fn reduced(source: i64, destination: i64) -> Self {
        let divisor = gcd(source, destination);
        let increments = Self {
            source: source / divisor,
            destination: destination / divisor,
        };
        debug_assert!(
            increments.source <= INCREMENT_LIMIT && increments.destination <= INCREMENT_LIMIT,
            "audio rates are small"
        );
        increments
    }
}

#[cfg(test)]
mod tests {
    use super::Resampler;
    use crate::audio_spec::AudioSpec;
    use crate::pcm_buffer::PcmBuffer;

    #[test]
    fn a_constant_stays_constant_and_lengths_follow_the_rates() {
        let spec = AudioSpec::new(44_100, 2);
        let pcm = PcmBuffer::from_interleaved(spec, vec![0.5; 44_100 * 2]);
        let mut resampler = Resampler::try_new(2, 44_100, 48_000).expect("a ratio");
        let mut frames = resampler.process(&pcm).samples().to_vec();
        frames.extend_from_slice(resampler.finish().samples());
        assert_eq!(frames.len(), 48_000 * 2, "one second either way");
        for sample in &frames {
            assert!((sample - 0.5).abs() < 1e-3, "{sample}");
        }
        assert!(Resampler::try_new(2, 48_000, 48_000).is_none());
        assert!(
            Resampler::try_new(2, u32::MAX, 48_000).is_none(),
            "no filter for a rate no file plays"
        );
    }

    #[test]
    fn bessel_i0_known_values() {
        assert!((super::bessel_i0(1.0) - 1.266_065_877_752_008_4).abs() < 1e-12);
        assert!((super::bessel_i0(20.0) - 4.355_828_255_955_353e7).abs() < 1e-3);
    }
}
