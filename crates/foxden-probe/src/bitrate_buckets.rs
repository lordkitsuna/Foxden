//! `BitrateBuckets`: a file's bytes per second of its timeline, and the
//! peak bitrate over a sliding window (ADR 0019: bitrate limits checked
//! against the peak a player has to sustain, not the file's average).

/// The window the peak is taken over, in seconds.
pub const PEAK_WINDOW_SECONDS: usize = 5;

/// Timelines longer than this (bogus timestamps) are cut.
const MAX_SECONDS: usize = 48 * 60 * 60;

/// Bytes per whole second of the timeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BitrateBuckets {
    bytes: Vec<u64>,
}

impl BitrateBuckets {
    /// Adds `bytes` at `seconds` (negative times count as 0; times past
    /// 48 hours are dropped).
    pub fn add(&mut self, seconds: f64, bytes: u64) {
        let Some(second) = second_of(seconds) else {
            return;
        };
        if self.bytes.len() <= second {
            self.bytes.resize(second + 1, 0);
        }
        self.bytes[second] += bytes;
    }

    /// Spreads `bytes` evenly over `[start, end)` seconds (at `start` when
    /// the span is empty or the end no time); the share past 48 hours is dropped, so a bogus
    /// end (a huge or infinite time) costs no more than 48 hours.
    pub fn spread(&mut self, start: f64, end: f64, bytes: u64) {
        let start = start.max(0.0);
        if end.is_nan() || end <= start {
            self.add(start, bytes);
            return;
        }
        let span = end - start;
        #[expect(clippy::cast_precision_loss, reason = "48 hours is exact")]
        let limit = end.min(MAX_SECONDS as f64);
        let mut given = 0_u64;
        let mut second = start.floor();
        while second < limit {
            let overlap = (second + 1.0).min(end) - second.max(start);
            let is_last = second + 1.0 >= end;
            let share = if is_last {
                bytes - given
            } else {
                // A share of `bytes` by the overlap, at most `bytes`.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    reason = "a fraction of bytes"
                )]
                let share = (bytes as f64 * overlap / span) as u64;
                share.min(bytes - given)
            };
            self.add(second, share);
            given += share;
            second += 1.0;
        }
    }

    /// Adds another track's buckets.
    pub fn merge(&mut self, other: &Self) {
        if self.bytes.len() < other.bytes.len() {
            self.bytes.resize(other.bytes.len(), 0);
        }
        for (mine, theirs) in self.bytes.iter_mut().zip(&other.bytes) {
            *mine += theirs;
        }
    }

    /// The highest bitrate in bits per second over any
    /// [`PEAK_WINDOW_SECONDS`] whole seconds; `None` for a shorter
    /// timeline.
    #[must_use]
    pub fn peak(&self) -> Option<i64> {
        let most = self
            .bytes
            .windows(PEAK_WINDOW_SECONDS)
            .map(|window| window.iter().sum::<u64>())
            .max()?;
        let window = u64::try_from(PEAK_WINDOW_SECONDS).unwrap_or(1);
        i64::try_from(most.saturating_mul(8) / window).ok()
    }
}

/// The whole second `seconds` falls in, if on the timeline.
fn second_of(seconds: f64) -> Option<usize> {
    if !seconds.is_finite() {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..48 hours"
    )]
    let second = seconds.max(0.0).floor() as usize;
    (second < MAX_SECONDS).then_some(second)
}

#[cfg(test)]
mod tests {
    use super::BitrateBuckets;
    use super::MAX_SECONDS;

    #[test]
    fn bogus_ends_stop_at_48_hours() {
        for end in [f64::INFINITY, 1e300, 1e12] {
            let mut buckets = BitrateBuckets::default();
            buckets.spread(0.0, end, 1_000);
            assert!(buckets.bytes.len() <= MAX_SECONDS, "{end}");
        }
        let mut buckets = BitrateBuckets::default();
        buckets.spread(1e300, f64::INFINITY, 1_000);
        assert!(buckets.bytes.is_empty(), "wholly past 48 hours");
        buckets.spread(0.0, f64::NAN, 1_000);
        buckets.spread(f64::NAN, 2.0, 1_000);
        assert!(buckets.bytes.len() <= 2);
    }

    #[test]
    fn peak_over_five_seconds() {
        let mut buckets = BitrateBuckets::default();
        for second in 0..10 {
            buckets.add(f64::from(second) + 0.5, 1_000);
        }
        assert_eq!(buckets.peak(), Some(8_000), "steady 1000 bytes a second");
        buckets.add(7.2, 10_000);
        assert_eq!(buckets.peak(), Some((5_000 + 10_000) * 8 / 5));
        let mut short = BitrateBuckets::default();
        short.add(3.9, 1_000);
        assert_eq!(short.peak(), None, "four seconds");
        assert_eq!(BitrateBuckets::default().peak(), None);
    }

    #[test]
    fn spreading_and_merging() {
        let mut spread = BitrateBuckets::default();
        spread.spread(0.5, 2.5, 1_000);
        assert_eq!(spread.bytes, [250, 500, 250]);
        spread.spread(3.0, 3.0, 7);
        assert_eq!(spread.bytes[3], 7, "an empty span");
        let mut other = BitrateBuckets::default();
        other.add(-1.0, 5);
        other.add(f64::NAN, 9);
        other.add(48.0 * 3600.0, 9);
        other.add(4.0, 1);
        spread.merge(&other);
        assert_eq!(spread.bytes, [255, 500, 250, 7, 1]);
    }
}
