//! `FormatTiming`: the format's start, duration and bit rate, worked out
//! from the streams as ffmpeg's `estimate_timings` does for every
//! container except MPEG-PS/TS (libavformat `demux.c`).

use crate::rational;
use crate::rational::Rational;

/// `AV_TIME_BASE`: format times are in microseconds.
pub const MICROS: i64 = 1_000_000;

/// One stream's timing in its own time base; `None` is `AV_NOPTS_VALUE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamTiming {
    pub time_base: Rational,
    pub start: Option<i64>,
    pub duration: Option<i64>,
    /// Subtitle and data streams only decide the start or end when nothing
    /// else does, or when within a second of the others.
    pub is_text: bool,
    /// The stream's bit rate from the container, for estimating durations
    /// when nothing has one.
    pub bit_rate: Option<i64>,
}

impl StreamTiming {
    fn micros_of(self, value: i64) -> i64 {
        rational::rescale(value, self.time_base.num * MICROS, self.time_base.den)
    }

    fn ticks_of(self, value: i64) -> i64 {
        rational::rescale(value, self.time_base.den, self.time_base.num * MICROS)
    }
}

/// The format's timing, in microseconds, and bit rate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatTiming {
    pub start: Option<i64>,
    pub duration: Option<i64>,
    pub bit_rate: Option<i64>,
}

impl FormatTiming {
    /// `estimate_timings`: when any stream or the container has a duration,
    /// streams without a start take the format's start and duration
    /// (`fill_all_stream_timings`); then the format is worked out again.
    /// `container_duration` is what the demuxer set itself (Matroska's
    /// segment duration), in microseconds. Otherwise durations are estimated
    /// from the streams' bit rates over the bytes after `data_offset`
    /// (where the demuxer's header ended).
    #[must_use]
    pub fn estimate(
        streams: &mut [StreamTiming],
        container_duration: Option<i64>,
        file_size: u64,
        data_offset: u64,
    ) -> Self {
        let mut format = Self {
            duration: container_duration,
            ..Self::default()
        };
        let has_duration =
            container_duration.is_some() || streams.iter().any(|stream| stream.duration.is_some());
        if has_duration {
            format.update(streams, file_size);
            for stream in streams.iter_mut().filter(|stream| stream.start.is_none()) {
                stream.start = format.start.map(|start| stream.ticks_of(start));
                if let Some(duration) = format.duration {
                    stream.duration = Some(stream.ticks_of(duration));
                }
            }
        } else {
            estimate_from_bit_rate(streams, file_size.saturating_sub(data_offset));
        }
        format.update(streams, file_size);
        format
    }

    /// `update_stream_timings`.
    fn update(&mut self, streams: &[StreamTiming], file_size: u64) {
        let mut start = Extent::default();
        let mut end = Extent::default();
        let mut longest = Extent::default();
        for stream in streams.iter().filter(|stream| stream.time_base.den != 0) {
            if let Some(first) = stream.start.map(|value| stream.micros_of(value)) {
                start.lowest(stream.is_text, first);
                if let Some(duration) = stream.duration {
                    end.highest(
                        stream.is_text,
                        first.saturating_add(stream.micros_of(duration)),
                    );
                }
            }
            if let Some(duration) = stream.duration {
                longest.highest(stream.is_text, stream.micros_of(duration));
            }
        }
        let start = start.earliest();
        let end = end.latest();
        let mut duration = longest.latest();
        if let Some(start) = start {
            self.start = Some(start);
            if let Some(end) = end.filter(|end| *end >= start) {
                duration = Some(duration.map_or(end - start, |longest| longest.max(end - start)));
            }
        }
        if self.duration.is_none() {
            self.duration = duration.filter(|duration| *duration > 0);
        }
        if let Some(duration) = self.duration.filter(|duration| *duration > 0) {
            self.bit_rate = Some(bit_rate(file_size, duration));
        }
    }
}

/// `estimate_timings_from_bit_rate`: every stream lasts as long as the
/// data takes at the summed bit rate.
fn estimate_from_bit_rate(streams: &mut [StreamTiming], data_size: u64) {
    let total = streams
        .iter()
        .filter_map(|stream| stream.bit_rate.filter(|rate| *rate > 0))
        .try_fold(0_i64, i64::checked_add)
        .unwrap_or(0);
    if total == 0 || data_size == 0 {
        return;
    }
    let bits = i64::try_from(data_size)
        .unwrap_or(i64::MAX)
        .saturating_mul(8);
    for stream in streams
        .iter_mut()
        .filter(|stream| stream.duration.is_none())
    {
        if stream.time_base.num <= i64::MAX / total {
            stream.duration = Some(rational::rescale(
                bits,
                stream.time_base.den,
                total * stream.time_base.num,
            ));
        }
    }
}

/// `filesize * 8 * AV_TIME_BASE / duration` in doubles, truncated.
#[must_use]
pub fn bit_rate(file_size: u64, duration_micros: i64) -> i64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "ffmpeg computes this in doubles"
    )]
    let bits = file_size as f64 * 8.0 * MICROS as f64 / duration_micros as f64;
    #[expect(clippy::cast_possible_truncation, reason = "ffmpeg truncates to int64")]
    let rate = bits as i64;
    rate
}

/// The primary (audio/video) and text extremes of starts or ends.
#[derive(Debug, Clone, Copy, Default)]
struct Extent {
    primary: Option<i64>,
    text: Option<i64>,
}

impl Extent {
    fn lowest(&mut self, is_text: bool, value: i64) {
        let slot = if is_text {
            &mut self.text
        } else {
            &mut self.primary
        };
        *slot = Some(slot.map_or(value, |old| old.min(value)));
    }

    fn highest(&mut self, is_text: bool, value: i64) {
        let slot = if is_text {
            &mut self.text
        } else {
            &mut self.primary
        };
        *slot = Some(slot.map_or(value, |old| old.max(value)));
    }

    /// The primary start, unless missing or the text start is earlier by
    /// less than a second.
    fn earliest(self) -> Option<i64> {
        match (self.primary, self.text) {
            (None, text) => text,
            (Some(primary), Some(text)) if primary > text && primary - text < MICROS => Some(text),
            (primary, _) => primary,
        }
    }

    /// The primary end (or duration), unless missing or the text one is
    /// later by less than a second.
    fn latest(self) -> Option<i64> {
        match (self.primary, self.text) {
            (None, text) => text,
            (Some(primary), Some(text)) if primary < text && text - primary < MICROS => Some(text),
            (primary, _) => primary,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(den: i64, start: Option<i64>, duration: Option<i64>, is_text: bool) -> StreamTiming {
        StreamTiming {
            time_base: Rational { num: 1, den },
            start,
            duration,
            is_text,
            bit_rate: None,
        }
    }

    #[test]
    fn container_duration_fills_streams_without_packets() {
        let mut streams = [
            stream(1000, Some(0), None, false),
            stream(1000, Some(-21), None, false),
            stream(90_000, None, None, false),
        ];
        let format = FormatTiming::estimate(&mut streams, Some(2_021_000), 34_969, 0);
        assert_eq!(format.start, Some(-21_000));
        assert_eq!(format.duration, Some(2_021_000));
        assert_eq!(format.bit_rate, Some(138_422), "truncated, not rounded");
        assert_eq!(streams[2].start, Some(-1890));
        assert_eq!(streams[2].duration, Some(181_890));
    }

    #[test]
    fn text_streams_count_only_near_the_others() {
        let mut streams = [
            stream(1000, Some(5000), Some(1000), false),
            stream(1000, Some(4500), Some(10), true),
        ];
        let format = FormatTiming::estimate(&mut streams, None, 1000, 0);
        assert_eq!(format.start, Some(4_500_000), "half a second earlier wins");
        let mut streams = [
            stream(1000, Some(5000), Some(1000), false),
            stream(1000, Some(0), Some(10), true),
        ];
        let format = FormatTiming::estimate(&mut streams, None, 1000, 0);
        assert_eq!(
            format.start,
            Some(5_000_000),
            "five seconds earlier is an outlier"
        );
        assert_eq!(format.duration, Some(1_000_000));
    }

    #[test]
    fn durations_from_bit_rates_when_nothing_has_one() {
        let mut streams = [StreamTiming {
            bit_rate: Some(128_000),
            ..stream(44_100, None, None, false)
        }];
        let format = FormatTiming::estimate(&mut streams, None, 160_100, 100);
        assert_eq!(
            streams[0].duration,
            Some(441_000),
            "160 000 bytes at 128 kb/s: 10 s"
        );
        assert_eq!(format.duration, Some(10_000_000));
        assert_eq!(format.bit_rate, Some(128_080), "then from the whole file");
    }
}
