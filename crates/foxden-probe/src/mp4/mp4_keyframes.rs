//! A video track's keyframes: its sync samples (`stss`; every sample
//! without one) at their presentation times (decode time from `stts`
//! plus the `ctts` offset), moved onto the movie timeline by the first
//! edit as ffmpeg's `mov` demuxer moves packet timestamps.

use foxden_core::KeyframeData;

use crate::mp4::track::Track;
use crate::rational;

/// Ticks (100 ns) per second.
const TICKS_PER_SECOND: i128 = 10_000_000;

/// More samples than a track has in 48 hours at 240 frames a second:
/// a sample count past it is bogus, and its keyframes are not listed.
const MAX_SAMPLES: u64 = 48 * 60 * 60 * 240;

/// The keyframes of `track` in a file lasting `duration_ticks`: those of
/// its `sample_count` samples (the time-to-sample runs may claim more).
#[must_use]
pub fn keyframes(track: &Track, movie_timescale: u32, duration_ticks: i64) -> Option<KeyframeData> {
    if track.timescale == 0 || track.sample_count > MAX_SAMPLES {
        return None;
    }
    let mut left = track.sample_count;
    let shift = edit_shift(track, movie_timescale);
    let sync = track.sync_samples.as_deref();
    let mut next_sync = 0;
    let mut offsets = track
        .offsets
        .iter()
        .flat_map(|run| std::iter::repeat_n(run.offset, run.count as usize));
    let mut decode = 0_i64;
    let mut number = 0_u32;
    let mut ticks = Vec::new();
    for run in &track.deltas {
        let count = u64::from(run.count).min(left);
        left -= count;
        for _ in 0..count {
            number = number.saturating_add(1);
            let presentation = decode
                .saturating_add(offsets.next().unwrap_or(0))
                .saturating_add(shift);
            decode = decode.saturating_add(i64::from(run.delta));
            let is_sync = match sync {
                None => true,
                Some(numbers) => {
                    while numbers.get(next_sync).is_some_and(|sync| *sync < number) {
                        next_sync += 1;
                    }
                    numbers.get(next_sync) == Some(&number)
                }
            };
            if is_sync {
                let scaled =
                    i128::from(presentation) * TICKS_PER_SECOND / i128::from(track.timescale);
                ticks.push(i64::try_from(scaled).ok()?);
            }
        }
    }
    KeyframeData::new(duration_ticks, ticks)
}

/// What the first edit adds to a presentation time, in track units: the
/// empty edits before it less its media time.
pub fn edit_shift(track: &Track, movie_timescale: u32) -> i64 {
    let Some(edits) = &track.edits else {
        return 0;
    };
    let mut delay = 0_i64;
    for edit in edits {
        if edit.media_time == -1 {
            let duration = i64::try_from(edit.segment_duration).unwrap_or(i64::MAX);
            delay += rational::rescale(
                duration,
                i64::from(track.timescale),
                i64::from(movie_timescale),
            );
            continue;
        }
        return delay - edit.media_time;
    }
    delay
}

#[cfg(test)]
mod tests {
    use crate::mp4::track::DeltaRun;
    use crate::mp4::track::Edit;
    use crate::mp4::track::OffsetRun;
    use crate::mp4::track::Track;

    fn track(sync_samples: Option<Vec<u32>>, edits: Option<Vec<Edit>>) -> Track {
        Track {
            timescale: 10,
            deltas: vec![DeltaRun {
                count: 6,
                delta: 10,
            }],
            offsets: vec![
                OffsetRun {
                    count: 1,
                    offset: 20,
                },
                OffsetRun {
                    count: 5,
                    offset: 0,
                },
            ],
            sync_samples,
            edits,
            sample_count: 6,
            ..Track::default()
        }
    }

    #[test]
    fn time_runs_count_only_the_samples_there_are() {
        let mut bogus = track(None, None);
        bogus.deltas = vec![DeltaRun {
            count: u32::MAX,
            delta: 10,
        }];
        let data = super::keyframes(&bogus, 1000, 100_000_000).expect("keyframes");
        let six = super::keyframes(&track(None, None), 1000, 100_000_000).expect("keyframes");
        assert_eq!(
            data.keyframe_ticks, six.keyframe_ticks,
            "the six samples of the track"
        );
        bogus.sample_count = u64::from(u32::MAX);
        assert!(
            super::keyframes(&bogus, 1000, 100_000_000).is_none(),
            "a bogus sample count"
        );
    }

    #[test]
    fn sync_samples_at_presentation_times() {
        let data =
            super::keyframes(&track(Some(vec![1, 4]), None), 1000, 100_000_000).expect("keyframes");
        assert_eq!(data.keyframe_ticks, [20_000_000, 30_000_000]);
    }

    #[test]
    fn every_sample_without_a_sync_table() {
        let data = super::keyframes(&track(None, None), 1000, 100_000_000).expect("keyframes");
        // The first sample shows at the third's time: counted once.
        assert_eq!(
            data.keyframe_ticks,
            [10_000_000, 20_000_000, 30_000_000, 40_000_000, 50_000_000]
        );
    }

    #[test]
    fn the_first_edit_moves_the_times() {
        let edits = vec![
            Edit {
                segment_duration: 500,
                media_time: -1,
            },
            Edit {
                segment_duration: 5000,
                media_time: 20,
            },
        ];
        let data = super::keyframes(&track(Some(vec![1, 4]), Some(edits)), 1000, 100_000_000)
            .expect("keyframes");
        // Half a second of delay, less two seconds of media time.
        assert_eq!(data.keyframe_ticks, [5_000_000, 15_000_000]);
    }
}
