//! `TimeCode` of libse: a time in (fractional) milliseconds.

/// Milliseconds per second.
const BASE_UNIT: f64 = 1000.0;
/// 99:59:59.999: longer times read as zero.
const MAX_TOTAL_MILLISECONDS: f64 = 359_999_999.0;
/// .NET ticks per millisecond.
const TICKS_PER_MILLISECOND: f64 = 10_000.0;

/// A libse time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TimeCode {
    pub total_milliseconds: f64,
}

impl TimeCode {
    /// `new TimeCode(hours, minutes, seconds, milliseconds)`.
    #[must_use]
    pub fn from_parts(hours: i32, minutes: i32, seconds: i32, milliseconds: i32) -> Self {
        let total = f64::from(hours) * 60.0 * 60.0 * BASE_UNIT
            + f64::from(minutes) * 60.0 * BASE_UNIT
            + f64::from(seconds) * BASE_UNIT
            + f64::from(milliseconds);
        Self {
            total_milliseconds: total,
        }
    }

    /// `TimeCode.TimeSpan.Ticks`: zero past 99:59:59.999 either way,
    /// else `TimeSpan.FromMilliseconds` (truncated to whole ticks).
    #[must_use]
    pub fn to_ticks(self) -> i64 {
        let total = self.total_milliseconds;
        if total > MAX_TOTAL_MILLISECONDS || total < -MAX_TOTAL_MILLISECONDS {
            return 0;
        }
        #[expect(clippy::cast_possible_truncation, reason = "bounded above")]
        let ticks = (total * TICKS_PER_MILLISECOND) as i64;
        ticks
    }

    /// `TimeCode.Milliseconds`: the millisecond component (signed).
    #[must_use]
    pub fn milliseconds(self) -> i32 {
        let component = (self.to_ticks() / 10_000) % 1000;
        i32::try_from(component).unwrap_or(0)
    }

    /// Sets the millisecond component, keeping the whole seconds.
    pub fn set_milliseconds(&mut self, milliseconds: i32) {
        let whole_seconds = self.to_ticks() / 10_000_000;
        #[expect(clippy::cast_precision_loss, reason = "a subtitle time")]
        let seconds = whole_seconds as f64;
        self.total_milliseconds = seconds * BASE_UNIT + f64::from(milliseconds);
    }
}

#[cfg(test)]
mod tests {
    use super::TimeCode;

    #[test]
    fn parts_ticks_and_milliseconds() {
        let time = TimeCode::from_parts(0, 2, 17, 440);
        assert_eq!(time.to_ticks(), 1_374_400_000);
        assert_eq!(time.milliseconds(), 440);
        let mut frames = TimeCode::from_parts(0, 0, 1, 12);
        frames.set_milliseconds(501);
        assert_eq!(frames.to_ticks(), 15_010_000);
        assert_eq!(
            TimeCode::from_parts(100, 0, 0, 0).to_ticks(),
            0,
            "past 99 hours"
        );
    }
}
