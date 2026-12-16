//! `SubtitleTrack`: Jellyfin's `SubtitleTrackInfo`, the events a parser
//! reads and a writer writes.

/// One cue (`SubtitleTrackEvent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleEvent {
    /// The paragraph number as text.
    pub id: String,
    /// Lines separated by `\n`.
    pub text: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// A parsed track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub events: Vec<SubtitleEvent>,
}

impl SubtitleTrack {
    /// `SubtitleEncoder.FilterEvents`: drops the leading events that start
    /// or end before `start_ticks`, then (with a positive `end_ticks`)
    /// everything from the first event starting after it, and moves the
    /// rest back by `start_ticks` unless `preserve_timestamps`.
    pub fn filter(&mut self, start_ticks: i64, end_ticks: i64, preserve_timestamps: bool) {
        let skipped = self
            .events
            .iter()
            .take_while(|event| {
                event.start_ticks - start_ticks < 0 || event.end_ticks - start_ticks < 0
            })
            .count();
        self.events.drain(..skipped);
        if end_ticks > 0 {
            let kept = self
                .events
                .iter()
                .take_while(|event| event.start_ticks <= end_ticks)
                .count();
            self.events.truncate(kept);
        }
        if !preserve_timestamps {
            for event in &mut self.events {
                event.end_ticks -= start_ticks;
                event.start_ticks -= start_ticks;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SubtitleEvent;
    use super::SubtitleTrack;

    fn track(times: &[(i64, i64)]) -> SubtitleTrack {
        let events = times
            .iter()
            .enumerate()
            .map(|(index, (start, end))| SubtitleEvent {
                id: (index + 1).to_string(),
                text: String::new(),
                start_ticks: *start,
                end_ticks: *end,
            })
            .collect();
        SubtitleTrack { events }
    }

    fn times(track: &SubtitleTrack) -> Vec<(i64, i64)> {
        track
            .events
            .iter()
            .map(|event| (event.start_ticks, event.end_ticks))
            .collect()
    }

    #[test]
    fn filtering_skips_leading_events_only() {
        let mut moved = track(&[(0, 5), (10, 20), (4, 6), (30, 40), (50, 60)]);
        moved.filter(10, 30, false);
        assert_eq!(
            times(&moved),
            [(0, 10), (-6, -4), (20, 30)],
            "an earlier event after the first kept stays"
        );
        let mut kept = track(&[(0, 5), (10, 20)]);
        kept.filter(10, 0, true);
        assert_eq!(times(&kept), [(10, 20)], "no end and original times");
    }
}
