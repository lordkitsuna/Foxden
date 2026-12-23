//! `EventTimeline`: which of a script's events show at a moment, without
//! looking at every event. Events are listed in fixed spans of time
//! (buckets) they overlap; one showing for many buckets (a sign over a
//! whole episode) is kept apart and looked at each time.

use crate::ass_text::StyledEvent;

/// The most buckets a script gets; long scripts get longer buckets.
const MAX_BUCKETS: f64 = 4096.0;
/// The shortest bucket, in seconds.
const MIN_BUCKET_SECONDS: f64 = 10.0;
/// Events overlapping more buckets than this are kept apart.
const MAX_BUCKETS_PER_EVENT: usize = 64;

/// The events by the time they show.
#[derive(Debug, Clone, Default)]
pub struct EventTimeline {
    bucket_seconds: f64,
    /// Per bucket, the events overlapping it, in file order.
    buckets: Vec<Vec<usize>>,
    /// Events overlapping too many buckets, in file order.
    long: Vec<usize>,
}

/// An event's time, as the timeline needs it.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: f64,
    end: f64,
}

impl EventTimeline {
    pub fn new(events: &[StyledEvent]) -> Self {
        let spans: Vec<Span> = events
            .iter()
            .map(|event| Span {
                start: event.start,
                end: event.end,
            })
            .collect();
        Self::from_spans(&spans)
    }

    fn from_spans(spans: &[Span]) -> Self {
        let last_end = spans
            .iter()
            .map(|span| span.end)
            .filter(|end| end.is_finite())
            .fold(0.0, f64::max);
        let bucket_seconds = (last_end / MAX_BUCKETS).max(MIN_BUCKET_SECONDS);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "at most MAX_BUCKETS"
        )]
        let count = (last_end / bucket_seconds).floor() as usize + 1;
        let mut timeline = Self {
            bucket_seconds,
            buckets: vec![Vec::new(); count],
            long: Vec::new(),
        };
        for (index, span) in spans.iter().enumerate() {
            // NaN times, or an end not after the start: never showing.
            if span.start.partial_cmp(&span.end) != Some(std::cmp::Ordering::Less) {
                continue;
            }
            if !span.start.is_finite() || !span.end.is_finite() {
                timeline.long.push(index);
                continue;
            }
            let first = timeline.bucket_of(span.start);
            let last = timeline.bucket_of(span.end);
            if last - first >= MAX_BUCKETS_PER_EVENT {
                timeline.long.push(index);
                continue;
            }
            for bucket in &mut timeline.buckets[first..=last] {
                bucket.push(index);
            }
        }
        timeline
    }

    /// The bucket holding `time` (the first or the last outside them).
    fn bucket_of(&self, time: f64) -> usize {
        let place = (time / self.bucket_seconds).floor();
        if place.is_nan() || place <= 0.0 {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a positive bucket number, clamped below"
        )]
        let place = place as usize;
        place.min(self.buckets.len() - 1)
    }

    /// The events showing at `time` (seconds), by index in file order.
    pub fn active(&self, events: &[StyledEvent], time: f64) -> Vec<usize> {
        self.showing(time, |index| {
            let event = &events[index];
            event.start <= time && time < event.end
        })
    }

    /// The events in `time`'s bucket, or kept apart, that `shows` keeps,
    /// in file order.
    fn showing(&self, time: f64, shows: impl Fn(usize) -> bool) -> Vec<usize> {
        let bucket = self.buckets.get(self.bucket_of(time));
        let mut active: Vec<usize> = bucket
            .into_iter()
            .flatten()
            .chain(&self.long)
            .copied()
            .filter(|index| shows(*index))
            .collect();
        active.sort_unstable();
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The events of `spans` showing at `time`, found by looking at all.
    fn every(spans: &[Span], time: f64) -> Vec<usize> {
        let mut active = Vec::new();
        for (index, span) in spans.iter().enumerate() {
            if span.start <= time && time < span.end {
                active.push(index);
            }
        }
        active
    }

    /// The timeline's answer for `spans` (as events of those times).
    fn found(timeline: &EventTimeline, spans: &[Span], time: f64) -> Vec<usize> {
        timeline.showing(time, |index| {
            spans[index].start <= time && time < spans[index].end
        })
    }

    #[test]
    fn finds_what_looking_at_every_event_finds() {
        // A fixed pseudo-random script: short lines, signs over minutes,
        // one over the whole file, and broken times.
        let mut seed = 0x2545_f491_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            #[expect(clippy::cast_precision_loss, reason = "test values")]
            let value = (seed % 10_000_000) as f64 / 1000.0;
            value
        };
        let mut spans = Vec::new();
        for index in 0..3000 {
            let start = next();
            let length = match index % 10 {
                0 => next() / 10.0,
                1 => 0.0,
                _ => next() / 2000.0,
            };
            spans.push(Span {
                start,
                end: start + length,
            });
        }
        spans.push(Span {
            start: 0.0,
            end: 10_000.0,
        });
        spans.push(Span {
            start: f64::NAN,
            end: 5.0,
        });
        spans.push(Span {
            start: 3.0,
            end: f64::INFINITY,
        });
        let timeline = EventTimeline::from_spans(&spans);
        assert!(timeline.buckets.len() <= MAX_BUCKETS as usize + 1);
        for step in 0..20_000 {
            let time = f64::from(step) * 0.5 - 2.0;
            assert_eq!(
                found(&timeline, &spans, time),
                every(&spans, time),
                "at {time}"
            );
        }
        for time in [f64::NAN, f64::INFINITY, -1e300, 1e300] {
            assert_eq!(found(&timeline, &spans, time), every(&spans, time));
        }
    }

    #[test]
    fn an_empty_script_has_one_empty_bucket() {
        let timeline = EventTimeline::from_spans(&[]);
        assert_eq!(found(&timeline, &[], 5.0), Vec::<usize>::new());
    }
}
