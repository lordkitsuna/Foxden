//! A track's presentation timing as ffmpeg's `mov` demuxer reports it:
//! the edit list decides the start and the duration, frame rates and bit
//! rate come from the sample tables.

use crate::mp4::track::Edit;
use crate::mp4::track::Track;
use crate::rational;

/// A track's timing in its own time units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub start_pts: i64,
    pub duration_ts: i64,
}

/// The earliest presentation time and the end of the last sample's
/// presentation (decode time + composition offset + duration). Worked out
/// a stretch at a time (a delta run cut where the offset runs change), so
/// tables claiming billions of samples cost no more than their runs.
fn presentation_span(track: &Track) -> (i64, i64) {
    let mut offsets = track.offsets.iter();
    // The current offset run: samples left in it and its offset (0 once
    // the runs end, as for samples past them).
    let mut offset_left = 0_u32;
    let mut offset = 0_i64;
    let mut decode = 0_i64;
    let mut first = i64::MAX;
    let mut end = 0_i64;
    for run in &track.deltas {
        let delta = i64::from(run.delta);
        let mut left = run.count;
        while left > 0 {
            if offset_left == 0 {
                match offsets.next() {
                    Some(next) => {
                        offset_left = next.count;
                        offset = next.offset;
                        continue;
                    }
                    None => {
                        offset_left = u32::MAX;
                        offset = 0;
                    }
                }
            }
            let count = left.min(offset_left);
            // The stretch's samples present at `decode + offset`, then one
            // `delta` apart; the last one ends `count` deltas on.
            let presentation = decode.saturating_add(offset);
            let span = i64::from(count).saturating_mul(delta);
            first = first.min(presentation);
            end = end.max(presentation.saturating_add(span));
            decode = decode.saturating_add(span);
            left -= count;
            offset_left -= count;
        }
    }
    (if first == i64::MAX { 0 } else { first }, end.max(decode))
}

/// The track's start and duration. With an edit list: empty edits delay
/// the start; each other edit adds its span, cut at the end of the media.
/// Without one: the first presentation time and the `mdhd` duration.
#[must_use]
pub fn timing(track: &Track, movie_timescale: u32) -> Timing {
    let (first, media_end) = presentation_span(track);
    let Some(edits) = track.edits.as_ref().filter(|edits| !edits.is_empty()) else {
        return Timing {
            start_pts: first,
            duration_ts: i64::try_from(track.media_duration).unwrap_or(i64::MAX),
        };
    };
    let to_track = |edit: &Edit| {
        rational::rescale(
            i64::try_from(edit.segment_duration).unwrap_or(i64::MAX),
            i64::from(track.timescale),
            i64::from(movie_timescale),
        )
    };
    let mut delay = 0;
    let mut duration = 0;
    for edit in edits {
        if edit.media_time == -1 {
            if duration == 0 {
                delay = to_track(edit).saturating_add(delay);
            }
            continue;
        }
        // Saturating: the times are the file's.
        let available = media_end.saturating_sub(edit.media_time).max(0);
        duration = to_track(edit).min(available).saturating_add(duration);
    }
    Timing {
        start_pts: delay,
        duration_ts: duration,
    }
}

/// Sum of decode deltas (ffmpeg's `duration_for_fps`).
#[must_use]
pub fn decode_duration(track: &Track) -> i64 {
    track
        .deltas
        .iter()
        .map(|run| i64::from(run.count).saturating_mul(i64::from(run.delta)))
        .fold(0_i64, i64::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::track::DeltaRun;
    use crate::mp4::track::OffsetRun;

    fn track(edits: Option<Vec<Edit>>) -> Track {
        Track {
            timescale: 48_000,
            media_duration: 97_024,
            deltas: vec![
                DeltaRun {
                    count: 94,
                    delta: 1024,
                },
                DeltaRun {
                    count: 1,
                    delta: 768,
                },
            ],
            edits,
            ..Track::default()
        }
    }

    #[test]
    fn edits_set_start_and_duration() {
        let primed = track(Some(vec![Edit {
            segment_duration: 2000,
            media_time: 1024,
        }]));
        assert_eq!(
            timing(&primed, 1000),
            Timing {
                start_pts: 0,
                duration_ts: 96_000
            }
        );
        let delayed = track(Some(vec![
            Edit {
                segment_duration: 500,
                media_time: -1,
            },
            Edit {
                segment_duration: 2000,
                media_time: 0,
            },
        ]));
        assert_eq!(
            timing(&delayed, 1000),
            Timing {
                start_pts: 24_000,
                duration_ts: 96_000
            }
        );
        let cut = track(Some(vec![Edit {
            segment_duration: 5000,
            media_time: 1024,
        }]));
        assert_eq!(
            timing(&cut, 1000).duration_ts,
            96_000,
            "cut at the end of the media"
        );
        assert_eq!(
            timing(&track(None), 1000),
            Timing {
                start_pts: 0,
                duration_ts: 97_024
            }
        );
    }

    #[test]
    fn composition_offsets_move_the_media_end() {
        let video = Track {
            timescale: 12_288,
            media_duration: 24_576,
            deltas: vec![DeltaRun {
                count: 48,
                delta: 512,
            }],
            offsets: vec![OffsetRun {
                count: 48,
                offset: 1024,
            }],
            edits: Some(vec![Edit {
                segment_duration: 2000,
                media_time: 1024,
            }]),
            ..Track::default()
        };
        assert_eq!(
            timing(&video, 1000),
            Timing {
                start_pts: 0,
                duration_ts: 24_576
            }
        );
    }

    /// `presentation_span` sample by sample, as it was written first.
    fn span_by_sample(track: &Track) -> (i64, i64) {
        let mut offsets = track
            .offsets
            .iter()
            .flat_map(|run| std::iter::repeat_n(run.offset, run.count as usize));
        let mut decode = 0_i64;
        let mut first = i64::MAX;
        let mut end = 0_i64;
        for run in &track.deltas {
            for _ in 0..run.count {
                let presentation = decode + offsets.next().unwrap_or(0);
                first = first.min(presentation);
                end = end.max(presentation + i64::from(run.delta));
                decode += i64::from(run.delta);
            }
        }
        (if first == i64::MAX { 0 } else { first }, end.max(decode))
    }

    #[test]
    fn the_span_is_worked_out_by_stretch() {
        let delta = |count, delta| DeltaRun { count, delta };
        let offset = |count, offset| OffsetRun { count, offset };
        for (deltas, offsets) in [
            (vec![delta(5, 10), delta(3, 7)], vec![]),
            (
                vec![delta(5, 10), delta(3, 7), delta(4, 0)],
                vec![offset(2, 20), offset(0, 99), offset(3, -5), offset(1, 40)],
            ),
            (vec![delta(2, 10)], vec![offset(5, 30), offset(2, 0)]),
            (vec![delta(6, 1)], vec![offset(1, 100), offset(5, 0)]),
        ] {
            let track = Track {
                deltas,
                offsets,
                ..Track::default()
            };
            assert_eq!(
                presentation_span(&track),
                span_by_sample(&track),
                "{track:?}"
            );
        }
    }

    #[test]
    fn tables_claiming_billions_of_samples_cost_their_runs() {
        // A thousand runs of 2^32 - 1 samples each: 8 bytes a run in the
        // file, 4 * 10^12 samples sample by sample.
        let track = Track {
            deltas: vec![
                DeltaRun {
                    count: u32::MAX,
                    delta: u32::MAX,
                };
                1000
            ],
            ..Track::default()
        };
        let (first, end) = presentation_span(&track);
        assert_eq!((first, end), (0, i64::MAX), "saturates");
        assert_eq!(decode_duration(&track), i64::MAX, "saturates");
    }
}
