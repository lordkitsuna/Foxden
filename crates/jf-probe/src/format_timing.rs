//! `FormatTiming`: the format's start, duration and bit rate, worked out
//! from the streams as ffmpeg's `estimate_timings` does for every
//! container except MPEG-PS/TS (libavformat `demux.c`), and chapter ends.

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
    /// segment duration), in microseconds.
    #[must_use]
    pub fn estimate(
        streams: &mut [StreamTiming],
        container_duration: Option<i64>,
        file_size: u64,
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

/// `compute_chapters_end`: chapters without an end (`None`) end where the
/// next one (by start) begins, else at the end of the file. `chapters` are
/// (start, end) in `1/scale` units.
pub fn chapter_ends(chapters: &mut [(i64, Option<i64>)], scale: i64, format: &FormatTiming) {
    let file_end = format
        .duration
        .filter(|duration| *duration > 0)
        .map(|duration| duration + format.start.unwrap_or(0));
    let mut order: Vec<usize> = (0..chapters.len()).collect();
    order.sort_by_key(|index| chapters[*index].0);
    for (position, index) in order.iter().enumerate() {
        let (start, end) = chapters[*index];
        if end.is_some() {
            continue;
        }
        let mut limit = file_end.map(|end| rational::rescale(end, scale, MICROS));
        if let Some(next) = order.get(position + 1).map(|next| chapters[*next].0)
            && next > start
            && limit.is_none_or(|limit| next < limit)
        {
            limit = Some(next);
        }
        chapters[*index].1 = Some(limit.filter(|limit| *limit >= start).unwrap_or(start));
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
        }
    }

    #[test]
    fn container_duration_fills_streams_without_packets() {
        let mut streams = [
            stream(1000, Some(0), None, false),
            stream(1000, Some(-21), None, false),
            stream(90_000, None, None, false),
        ];
        let format = FormatTiming::estimate(&mut streams, Some(2_021_000), 34_969);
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
        let format = FormatTiming::estimate(&mut streams, None, 1000);
        assert_eq!(format.start, Some(4_500_000), "half a second earlier wins");
        let mut streams = [
            stream(1000, Some(5000), Some(1000), false),
            stream(1000, Some(0), Some(10), true),
        ];
        let format = FormatTiming::estimate(&mut streams, None, 1000);
        assert_eq!(
            format.start,
            Some(5_000_000),
            "five seconds earlier is an outlier"
        );
        assert_eq!(format.duration, Some(1_000_000));
    }

    #[test]
    fn open_chapters_end_at_the_next_or_the_file() {
        let format = FormatTiming {
            start: Some(0),
            duration: Some(3_000_000),
            bit_rate: None,
        };
        let mut chapters = [(1000, None), (0, None), (2000, Some(2500))];
        chapter_ends(&mut chapters, 1000, &format);
        assert_eq!(
            chapters,
            [(1000, Some(2000)), (0, Some(1000)), (2000, Some(2500))]
        );
        let mut last = [(2000, None)];
        chapter_ends(&mut last, 1000, &format);
        assert_eq!(last, [(2000, Some(3000))]);
    }
}
