//! A track's presentation timing as ffmpeg's `mov` demuxer reports it:
//! the edit list decides the start and the duration, frame rates and bit
//! rate come from the sample tables.

use crate::mp4::track::Edit;
use crate::mp4::track::Track;

/// A track's timing in its own time units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub start_pts: i64,
    pub duration_ts: i64,
}

/// `av_rescale(value, multiplier, divisor)`: rounded to nearest, halves
/// away from zero.
#[must_use]
pub fn rescale(value: i64, multiplier: i64, divisor: i64) -> i64 {
    if divisor == 0 {
        return 0;
    }
    let product = i128::from(value) * i128::from(multiplier);
    let divisor = i128::from(divisor);
    let half = divisor / 2;
    let rounded = if product >= 0 {
        (product + half) / divisor
    } else {
        (product - half) / divisor
    };
    i64::try_from(rounded).unwrap_or(if rounded > 0 { i64::MAX } else { i64::MIN })
}

/// The earliest presentation time and the end of the last sample's
/// presentation (decode time + composition offset + duration).
fn presentation_span(track: &Track) -> (i64, i64) {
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
        rescale(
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
                delay += to_track(edit);
            }
            continue;
        }
        let available = (media_end - edit.media_time).max(0);
        duration += to_track(edit).min(available);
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
        .map(|run| i64::from(run.count) * i64::from(run.delta))
        .sum()
}

/// A reduced fraction as ffprobe prints it (`num/den`).
#[must_use]
pub fn fraction(numerator: i64, denominator: i64) -> String {
    let divisor = gcd(numerator.unsigned_abs(), denominator.unsigned_abs()).max(1);
    let divisor = i64::try_from(divisor).unwrap_or(1);
    format!("{}/{}", numerator / divisor, denominator / divisor)
}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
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

    #[test]
    fn fractions_and_rounding() {
        assert_eq!(fraction(12_288 * 48, 24_576), "24/1");
        assert_eq!(fraction(30_000, 1001), "30000/1001");
        assert_eq!(rescale(5, 1, 2), 3);
        assert_eq!(rescale(-5, 1, 2), -3);
    }
}
