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
    /// Steady shares over runs of whole seconds, as differences: `steps[s]`
    /// starts a share at second `s` and a negative one ends it. A spread
    /// over a long (bogus) span costs one entry, not one per second.
    steps: Vec<i64>,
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
        // Whole seconds before this one are inside the span and not its
        // last: they all get the same share.
        let steady_end = (end - 1.0).ceil().min(limit.ceil());
        let mut given = 0_u64;
        let mut second = start.floor();
        while second < limit {
            let overlap = (second + 1.0).min(end) - second.max(start);
            let is_last = second + 1.0 >= end;
            if !is_last && overlap >= 1.0 && second < steady_end {
                // `overlap` is exactly 1: the share below, at most what is
                // left, for each second up to `steady_end`.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    reason = "a fraction of bytes; seconds within 48 hours"
                )]
                let (share, count) = ((bytes as f64 / span) as u64, (steady_end - second) as u64);
                let left = bytes - given;
                let full = left.checked_div(share).map_or(count, |fit| count.min(fit));
                self.step(second, full, share);
                given += full * share;
                if full < count {
                    // What is left (less than a share), then nothing.
                    #[expect(clippy::cast_precision_loss, reason = "seconds within 48 hours")]
                    self.add(second + full as f64, bytes - given);
                    given = bytes;
                }
                #[expect(clippy::cast_precision_loss, reason = "seconds within 48 hours")]
                let skipped = count as f64;
                second += skipped;
                continue;
            }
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

    /// Adds `share` to each of the `count` seconds from `first`.
    fn step(&mut self, first: f64, count: u64, share: u64) {
        let (Some(first), Ok(count), Ok(share)) = (
            second_of(first),
            usize::try_from(count),
            i64::try_from(share),
        ) else {
            return;
        };
        if count == 0 {
            return;
        }
        // Resized even for a share of 0: the seconds are on the timeline
        // (a peak needs five of them).
        let end = (first + count).min(MAX_SECONDS);
        if self.steps.len() <= end {
            self.steps.resize(end + 1, 0);
        }
        self.steps[first] += share;
        self.steps[end] -= share;
    }

    /// The bytes of each second, steady shares included.
    fn settled(&self) -> Vec<u64> {
        let mut bytes = self.bytes.clone();
        // `steps` reaches one past the last second it covers.
        let covered = self.steps.len().saturating_sub(1);
        if bytes.len() < covered {
            bytes.resize(covered, 0);
        }
        let mut running = 0_i64;
        for (second, step) in self.steps.iter().enumerate() {
            running += step;
            if running != 0 {
                bytes[second] += running.unsigned_abs();
            }
        }
        bytes
    }

    /// Adds another track's buckets.
    pub fn merge(&mut self, other: &Self) {
        if self.bytes.len() < other.bytes.len() {
            self.bytes.resize(other.bytes.len(), 0);
        }
        for (mine, theirs) in self.bytes.iter_mut().zip(&other.bytes) {
            *mine += theirs;
        }
        if self.steps.len() < other.steps.len() {
            self.steps.resize(other.steps.len(), 0);
        }
        for (mine, theirs) in self.steps.iter_mut().zip(&other.steps) {
            *mine += theirs;
        }
    }

    /// The highest bitrate in bits per second over any
    /// [`PEAK_WINDOW_SECONDS`] whole seconds; `None` for a shorter
    /// timeline.
    #[must_use]
    pub fn peak(&self) -> Option<i64> {
        let most = self
            .settled()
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
            assert!(buckets.settled().len() <= MAX_SECONDS, "{end}");
        }
        let mut buckets = BitrateBuckets::default();
        buckets.spread(1e300, f64::INFINITY, 1_000);
        assert!(buckets.settled().is_empty(), "wholly past 48 hours");
        buckets.spread(0.0, f64::NAN, 1_000);
        buckets.spread(f64::NAN, 2.0, 1_000);
        assert!(buckets.settled().len() <= 2);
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
        assert_eq!(spread.settled(), [250, 500, 250]);
        spread.spread(3.0, 3.0, 7);
        assert_eq!(spread.settled()[3], 7, "an empty span");
        let mut other = BitrateBuckets::default();
        other.add(-1.0, 5);
        other.add(f64::NAN, 9);
        other.add(48.0 * 3600.0, 9);
        other.add(4.0, 1);
        spread.merge(&other);
        assert_eq!(spread.settled(), [255, 500, 250, 7, 1]);
    }

    /// The spread before steady shares were kept as steps: one share per
    /// second, each worked out on its own.
    fn spread_second_by_second(start: f64, end: f64, bytes: u64) -> Vec<u64> {
        let mut buckets = BitrateBuckets::default();
        let start = start.max(0.0);
        if end.is_nan() || end <= start {
            buckets.add(start, bytes);
            return buckets.settled();
        }
        let span = end - start;
        let limit = end.min(MAX_SECONDS as f64);
        let mut given = 0_u64;
        let mut second = start.floor();
        while second < limit {
            let overlap = (second + 1.0).min(end) - second.max(start);
            let share = if second + 1.0 >= end {
                bytes - given
            } else {
                ((bytes as f64 * overlap / span) as u64).min(bytes - given)
            };
            buckets.add(second, share);
            given += share;
            second += 1.0;
        }
        buckets.settled()
    }

    #[test]
    fn steady_shares_match_second_by_second() {
        let spans = [
            (0.0, 1.0),
            (0.5, 2.5),
            (0.25, 7.75),
            (1.0, 9.0),
            (2.0, 2.5),
            (3.3, 100.0),
            (0.0, 1e12),
            (10.0, f64::INFINITY),
        ];
        for (start, end) in spans {
            for bytes in [0, 1, 7, 999, 1_000_000, 123_456_789] {
                let mut buckets = BitrateBuckets::default();
                buckets.spread(start, end, bytes);
                assert_eq!(
                    buckets.settled(),
                    spread_second_by_second(start, end, bytes),
                    "{start}..{end}, {bytes} bytes"
                );
            }
        }
        // A bogus span is a step, not 172,800 seconds of work: a million
        // of them (a crafted file's clusters) took minutes.
        let mut buckets = BitrateBuckets::default();
        for _ in 0..1_000_000 {
            buckets.spread(0.0, 172_800.0, 172_800 * 3);
        }
        assert_eq!(
            buckets.settled().iter().sum::<u64>(),
            172_800 * 3 * 1_000_000
        );
    }
}
