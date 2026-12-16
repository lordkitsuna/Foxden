//! `SampleClock`: decoded audio's positions in samples from its packets'
//! times, as ffmpeg's decoder places them (`audio_ts_process` with
//! `av_rescale_delta`): each frame follows the one before, clipped into
//! the span of positions its packet's rounded time allows, and placed
//! afresh after a gap or a jump.

use foxden_probe::Rational;

/// The clock of one stream at one sample rate.
#[derive(Debug, Clone)]
pub(crate) struct SampleClock {
    time_base: Rational,
    rate: i64,
    /// The previous frame's position and length.
    previous: Option<Frame>,
    /// Where the next frame follows on, unless a gap reset it
    /// (`last_filter_in_rescale_delta`).
    next: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    position: i64,
    length: i64,
}

/// Which way `rescale` rounds.
#[derive(Debug, Clone, Copy)]
enum Rounding {
    Down,
    Up,
}

impl SampleClock {
    pub(crate) fn new(time_base: Rational, rate: u32) -> Self {
        Self {
            time_base,
            rate: i64::from(rate),
            previous: None,
            next: None,
        }
    }

    /// The position of a frame of `length` samples from a packet at
    /// `pts` (in the time base), if it had one.
    pub(crate) fn place(&mut self, pts: Option<i64>, length: usize) -> i64 {
        let length = i64::try_from(length).unwrap_or(i64::MAX);
        let predicted = self
            .previous
            .map_or(0, |frame| frame.position + frame.length);
        let position = match pts {
            None => {
                // A time in samples already: rounded simply.
                self.next = Some(predicted + length);
                predicted
            }
            Some(pts) => {
                if self.previous.is_some() && pts > self.to_time_base_up(predicted) {
                    self.next = None;
                }
                self.rescale_delta(pts, length)
            }
        };
        self.previous = Some(Frame { position, length });
        position
    }

    /// `av_rescale_delta` from the time base to samples.
    fn rescale_delta(&mut self, pts: i64, length: i64) -> i64 {
        let simple = |clock: &mut Self| {
            let position = clock.to_samples(pts);
            clock.next = Some(position + length);
            position
        };
        // A time base as fine as samples needs no smoothing.
        let finer = self.time_base.num * self.rate <= self.time_base.den;
        let Some(next) = self.next.filter(|_| length > 0 && !finer) else {
            return simple(self);
        };
        let low = self.to_samples_rounded(2 * pts - 1, Rounding::Down) >> 1;
        let high = (self.to_samples_rounded(2 * pts + 1, Rounding::Up) + 1) >> 1;
        if next < 2 * low - high || next > 2 * high - low {
            return simple(self);
        }
        let position = next.clamp(low, high);
        self.next = Some(position + length);
        position
    }

    /// A time as a position, rounded to nearest (`av_rescale_q`).
    fn to_samples(&self, time: i64) -> i64 {
        foxden_probe::rescale(time, self.time_base.num * self.rate, self.time_base.den)
    }

    fn to_samples_rounded(&self, time: i64, rounding: Rounding) -> i64 {
        divide(
            i128::from(time) * i128::from(self.time_base.num) * i128::from(self.rate),
            i128::from(self.time_base.den),
            rounding,
        )
    }

    /// A position as a time, rounded up.
    fn to_time_base_up(&self, position: i64) -> i64 {
        divide(
            i128::from(position) * i128::from(self.time_base.den),
            i128::from(self.time_base.num) * i128::from(self.rate),
            Rounding::Up,
        )
    }
}

fn divide(numerator: i128, divisor: i128, rounding: Rounding) -> i64 {
    if divisor == 0 {
        return 0;
    }
    let quotient = numerator.div_euclid(divisor);
    let quotient = match rounding {
        Rounding::Down => quotient,
        Rounding::Up if numerator.rem_euclid(divisor) != 0 => quotient + 1,
        Rounding::Up => quotient,
    };
    i64::try_from(quotient).unwrap_or(if quotient > 0 { i64::MAX } else { i64::MIN })
}

#[cfg(test)]
mod tests {
    use foxden_probe::Rational;

    use super::SampleClock;

    #[test]
    fn rounded_times_are_pulled_back_in_line() {
        // 1024-sample frames at 96 kHz in milliseconds: 10.667 ms each.
        let mut clock = SampleClock::new(Rational { num: 1, den: 1000 }, 96_000);
        assert_eq!(clock.place(Some(2283), 1024), 219_168);
        // 2293 ms allows 220 080..=220 176; following on gives 220 192.
        assert_eq!(clock.place(Some(2293), 1024), 220_176);
        assert_eq!(clock.place(Some(2304), 1024), 221_200);
    }

    #[test]
    fn a_gap_places_afresh() {
        let mut clock = SampleClock::new(Rational { num: 1, den: 1000 }, 48_000);
        assert_eq!(clock.place(Some(0), 1024), 0);
        assert_eq!(clock.place(Some(500), 1024), 24_000);
        assert_eq!(clock.place(None, 1024), 25_024);
    }

    #[test]
    fn sample_time_bases_are_exact() {
        let mut clock = SampleClock::new(
            Rational {
                num: 1,
                den: 44_100,
            },
            44_100,
        );
        assert_eq!(clock.place(Some(1000), 1024), 1000);
        assert_eq!(clock.place(Some(2030), 1024), 2030);
    }
}
