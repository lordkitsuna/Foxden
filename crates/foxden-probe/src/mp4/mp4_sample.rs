//! `Mp4Sample`: where a track's samples are and when they play, from its
//! sample tables (ffmpeg's `mov_build_index`, single edit lists only).

use crate::mp4::mp4_keyframes;
use crate::mp4::track;
use crate::mp4::track::Track;
use crate::rational;

/// Samples per packet when uncompressed audio is read by chunk.
const CHUNK_PACKET_SAMPLES: u32 = 1024;

/// One sample (or, for uncompressed audio, up to 1024 of them), in the
/// track's time units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mp4Sample {
    pub offset: u64,
    pub size: u32,
    pub dts: i64,
    pub pts: i64,
    pub duration: i64,
    pub keyframe: bool,
}

impl Mp4Sample {
    /// The track's samples in decode order, times moved by the first edit,
    /// within `limits` (the tables can claim billions of samples a few
    /// bytes describe).
    #[must_use]
    pub fn list(track: &Track, movie_timescale: u32, limits: Limits) -> Vec<Self> {
        let shift = mp4_keyframes::edit_shift(track, movie_timescale);
        let by_chunk =
            &track.handler == b"soun" && matches!(track.deltas.as_slice(), [run] if run.delta == 1);
        let mut list = match (by_chunk, track.fixed_sample_size) {
            (true, Some(sample_size)) => chunk_packets(track, sample_size, shift, limits),
            _ => samples(track, shift, limits),
        };
        // Samples presenting after the edit ends are not played
        // (`mov_fix_index`).
        if let Some(end) = edit_end(track, movie_timescale, shift) {
            list.retain(|sample| sample.pts < end);
        }
        list
    }
}

/// How many samples a list may hold, and where the file ends: no sample
/// lies past it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub most: usize,
    pub file_size: u64,
}

impl Limits {
    /// Whether a sample of `size` bytes at `offset` lies in the file.
    fn holds(self, offset: u64, size: u32) -> bool {
        offset.saturating_add(u64::from(size)) <= self.file_size
    }
}

/// Where the first edit with media ends on the moved timeline: its media
/// time moved by `shift`, plus its duration in track units.
fn edit_end(track: &Track, movie_timescale: u32, shift: i64) -> Option<i64> {
    let edit = track
        .edits
        .as_ref()?
        .iter()
        .find(|edit| edit.media_time != -1)?;
    let duration = rational::rescale(
        i64::try_from(edit.segment_duration).ok()?,
        i64::from(track.timescale),
        i64::from(movie_timescale.max(1)),
    );
    (duration > 0).then_some(
        edit.media_time
            .saturating_add(shift)
            .saturating_add(duration),
    )
}

/// Each chunk's first sample number (1-based stsc runs) and sample count.
fn chunk_samples(track: &Track) -> Vec<(u64, u32)> {
    let Some(locations) = &track.locations else {
        return Vec::new();
    };
    let mut chunks = Vec::with_capacity(locations.chunk_offsets.len());
    let mut run = 0;
    for (index, offset) in locations.chunk_offsets.iter().enumerate() {
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        while locations
            .chunk_runs
            .get(run + 1)
            .is_some_and(|(first, _)| *first <= number)
        {
            run += 1;
        }
        let count = locations
            .chunk_runs
            .get(run)
            .map_or(0, |(_, samples)| *samples);
        chunks.push((*offset, count));
    }
    chunks
}

/// One entry per sample.
fn samples(track: &Track, shift: i64, limits: Limits) -> Vec<Mp4Sample> {
    let sizes = track
        .locations
        .as_ref()
        .map_or(&[][..], |locations| &locations.sizes);
    let total = usize::try_from(track.sample_count.min(track::MAX_SAMPLES))
        .unwrap_or(0)
        .min(limits.most);
    let mut durations = track
        .deltas
        .iter()
        .flat_map(|run| std::iter::repeat_n(i64::from(run.delta), run.count as usize));
    let mut offsets = track
        .offsets
        .iter()
        .flat_map(|run| std::iter::repeat_n(run.offset, run.count as usize));
    let sync = track.sync_samples.as_deref();
    let mut next_sync = 0;
    // Reserved as samples are found, not as the tables claim.
    let mut list = Vec::with_capacity(total.min(1 << 16));
    let mut dts = shift;
    for (chunk_offset, count) in chunk_samples(track) {
        let mut position = chunk_offset;
        for _ in 0..count {
            if list.len() >= total {
                return list;
            }
            let size = track
                .fixed_sample_size
                .or_else(|| sizes.get(list.len()).copied())
                .unwrap_or(0);
            if !limits.holds(position, size) {
                return list;
            }
            let number = u32::try_from(list.len() + 1).unwrap_or(u32::MAX);
            let keyframe = sync.is_none_or(|numbers| {
                while numbers.get(next_sync).is_some_and(|found| *found < number) {
                    next_sync += 1;
                }
                numbers.get(next_sync) == Some(&number)
            });
            let duration = durations.next().unwrap_or(0);
            list.push(Mp4Sample {
                offset: position,
                size,
                dts,
                pts: dts.saturating_add(offsets.next().unwrap_or(0)),
                duration,
                keyframe,
            });
            position += u64::from(size);
            dts = dts.saturating_add(duration);
        }
    }
    list
}

/// Uncompressed audio: each chunk split into packets of up to 1024
/// samples of `sample_size` bytes.
fn chunk_packets(track: &Track, sample_size: u32, shift: i64, limits: Limits) -> Vec<Mp4Sample> {
    let mut list = Vec::new();
    let mut dts = shift;
    // The chunk table may claim more samples than the track has.
    let mut unread = track.sample_count;
    let most = usize::try_from(track::MAX_SAMPLES)
        .unwrap_or(usize::MAX)
        .min(limits.most);
    for (chunk_offset, count) in chunk_samples(track) {
        let mut position = chunk_offset;
        let mut left = u32::try_from(unread.min(u64::from(count))).unwrap_or(count);
        unread -= u64::from(left);
        while left > 0 && list.len() < most {
            let samples = left.min(CHUNK_PACKET_SAMPLES);
            let size = samples.saturating_mul(sample_size);
            if !limits.holds(position, size) {
                return list;
            }
            list.push(Mp4Sample {
                offset: position,
                size,
                dts,
                pts: dts,
                duration: i64::from(samples),
                keyframe: true,
            });
            position += u64::from(size);
            dts = dts.saturating_add(i64::from(samples));
            left -= samples;
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::Limits;
    use super::Mp4Sample;
    use crate::mp4::track::DeltaRun;
    use crate::mp4::track::Edit;
    use crate::mp4::track::OffsetRun;
    use crate::mp4::track::SampleLocations;
    use crate::mp4::track::Track;

    /// A track of `sample_count` samples whose one chunk claims 2^32.
    fn claiming_too_much(handler: &[u8; 4], sample_count: u64) -> Track {
        Track {
            handler: *handler,
            timescale: 1000,
            sample_count,
            fixed_sample_size: Some(2),
            deltas: vec![DeltaRun {
                count: u32::MAX,
                delta: 1,
            }],
            locations: Some(SampleLocations {
                chunk_runs: vec![(1, u32::MAX)],
                chunk_offsets: vec![0],
                sizes: Vec::new(),
            }),
            ..Track::default()
        }
    }

    impl Limits {
        const NONE: Self = Self {
            most: usize::MAX,
            file_size: u64::MAX,
        };
    }

    #[test]
    fn tables_claiming_more_samples_give_only_the_tracks() {
        let video = Mp4Sample::list(&claiming_too_much(b"vide", 3), 1000, Limits::NONE);
        assert_eq!(video.len(), 3);
        let audio = Mp4Sample::list(&claiming_too_much(b"soun", 3000), 1000, Limits::NONE);
        let samples: i64 = audio.iter().map(|packet| packet.duration).sum();
        assert_eq!(samples, 3000, "read by chunk, but no more samples");
    }

    #[test]
    fn lists_stop_at_the_end_of_the_file_and_the_budget() {
        // 2^32 - 1 samples of 2 bytes claimed by a file of 100 bytes.
        let track = claiming_too_much(b"vide", u64::from(u32::MAX));
        assert_eq!(
            Mp4Sample::list(
                &track,
                1000,
                Limits {
                    most: usize::MAX,
                    file_size: 100
                }
            )
            .len(),
            50,
            "the samples that fit in the file"
        );
        assert_eq!(
            Mp4Sample::list(
                &track,
                1000,
                Limits {
                    most: 7,
                    file_size: 100
                }
            )
            .len(),
            7,
            "the budget"
        );
        let audio = claiming_too_much(b"soun", u64::from(u32::MAX));
        let packets = Mp4Sample::list(
            &audio,
            1000,
            Limits {
                most: usize::MAX,
                file_size: 4096,
            },
        );
        assert!(
            packets
                .iter()
                .all(|packet| packet.offset + u64::from(packet.size) <= 4096),
            "packets in the file"
        );
    }

    #[test]
    fn extreme_edit_times_saturate() {
        // An edit starting at i64::MAX moves the samples to -i64::MAX; a
        // negative composition offset would then go below i64::MIN.
        let track = Track {
            edits: Some(vec![Edit {
                segment_duration: 1000,
                media_time: i64::MAX,
            }]),
            offsets: vec![OffsetRun {
                count: 3,
                offset: -5,
            }],
            ..claiming_too_much(b"vide", 3)
        };
        let samples = Mp4Sample::list(&track, 1000, Limits::NONE);
        let times: Vec<(i64, i64)> = samples
            .iter()
            .map(|sample| (sample.dts, sample.pts))
            .collect();
        assert_eq!(
            times,
            [
                (-i64::MAX, i64::MIN),
                (-i64::MAX + 1, i64::MIN),
                (-i64::MAX + 2, i64::MIN),
            ],
            "presentation times saturate"
        );
        // An edit starting at i64::MIN moves them to i64::MAX, past the
        // edit's (saturated) end.
        let track = Track {
            edits: Some(vec![Edit {
                segment_duration: 1000,
                media_time: i64::MIN,
            }]),
            ..track
        };
        assert!(
            Mp4Sample::list(&track, 1000, Limits::NONE).is_empty(),
            "no sample within the edit"
        );
    }
}
