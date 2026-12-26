//! The bytes per second of a Matroska file from its clusters' sizes and
//! timestamps, for the peak bitrate (ADR 0019). Each cluster's bytes are
//! spread from its timestamp to the next cluster's (the last one's to the
//! segment's duration, else over the previous cluster's span); only
//! cluster headers and timestamps are read, the blocks are skipped.
//!
//! With `Cues` pointing at the first cluster, the sizes come from the cue
//! points instead, without reading the clusters: the bytes from one cued
//! cluster to the next (the last to the end of the clusters) start at the
//! earliest cue time in that cluster. A run spanning more than the peak
//! window (the Cues skip clusters, or a long keyframe interval) would
//! average a burst away, so its clusters are walked as above.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::bitrate_buckets::BitrateBuckets;
use crate::bitrate_buckets::PEAK_WINDOW_SECONDS;
use crate::matroska::cue_points::CuePoints;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::element;
use crate::matroska::ids;
use crate::matroska::segment_layout::SegmentLayout;

/// A file with more clusters than this is not measured.
const MAX_CLUSTERS: usize = 1_000_000;
/// How many children a cluster's timestamp may come after.
const TIMESTAMP_SEARCH: usize = 4;

/// Bytes of the file from a point of the timeline on: one cluster when
/// walked, a cued cluster and the ones up to the next cued one when taken
/// from the Cues.
#[derive(Debug, Clone, Copy)]
struct ClusterBytes {
    seconds: f64,
    bytes: u64,
}

/// A cluster the Cues point at, at the earliest time they give in it.
#[derive(Debug, Clone, Copy)]
struct CuedCluster {
    position: u64,
    seconds: f64,
}

/// The buckets from the first cluster on, from the Cues where they
/// index the clusters closely enough, else from the clusters; `None`
/// without clusters, when a cluster read has an unknown size or no
/// timestamp (a live recording), or there are too many.
///
/// # Errors
/// Reading fails.
pub fn buckets<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    cues: &CuePoints,
    time_scale: u64,
    duration_seconds: Option<f64>,
) -> Result<Option<BitrateBuckets>, ProbeError> {
    let Some(first) = layout.first_cluster else {
        return Ok(None);
    };
    let segment_end = layout.segment_end;
    let cued = cued_clusters(cues, first, segment_end, time_scale);
    if cued.first().is_none_or(|cluster| cluster.position != first) {
        return cluster_buckets(reader, first, segment_end, time_scale, duration_seconds);
    }
    let Some(runs) = cued_runs(reader, layout, &cued, time_scale, duration_seconds)? else {
        return Ok(None);
    };
    Ok(Some(spread(&runs, duration_seconds)))
}

/// The buckets from every cluster from `first_cluster` on.
///
/// # Errors
/// Reading fails.
fn cluster_buckets<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    first_cluster: u64,
    segment_end: u64,
    time_scale: u64,
    duration_seconds: Option<f64>,
) -> Result<Option<BitrateBuckets>, ProbeError> {
    let mut runs = Vec::new();
    let span = ByteSpan {
        from: first_cluster,
        until: segment_end,
    };
    if !walk(reader, span, segment_end, time_scale, &mut runs)? {
        return Ok(None);
    }
    Ok(Some(spread(&runs, duration_seconds)))
}

/// The clusters the Cues point at inside the segment, by position, each
/// at its earliest cue time (of any track).
fn cued_clusters(
    cues: &CuePoints,
    first_cluster: u64,
    segment_end: u64,
    time_scale: u64,
) -> Vec<CuedCluster> {
    let mut found = Vec::new();
    for cue in cues.all() {
        let Some(position) = cue
            .cluster
            .filter(|position| (first_cluster..segment_end).contains(position))
        else {
            continue;
        };
        found.push(CuedCluster {
            position,
            seconds: seconds_of(cue.time, time_scale),
        });
    }
    found.sort_by(|one, other| {
        one.position
            .cmp(&other.position)
            .then(one.seconds.total_cmp(&other.seconds))
    });
    // The first of each position is its earliest time.
    found.dedup_by_key(|cluster| cluster.position);
    found
}

/// The runs of bytes from one cued cluster to the next; a run longer
/// than the peak window, by its cue times, is walked cluster by cluster.
/// `None` as for [`buckets`].
///
/// # Errors
/// Reading fails.
fn cued_runs<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    cued: &[CuedCluster],
    time_scale: u64,
    duration_seconds: Option<f64>,
) -> Result<Option<Vec<ClusterBytes>>, ProbeError> {
    let segment_end = layout.segment_end;
    let last = cued.last().map_or(segment_end, |cluster| cluster.position);
    // The clusters end at the first element known after the last cued one
    // (the Cues themselves, Tags), else at the segment's end.
    let clusters_end = layout
        .elements
        .iter()
        .map(|header| header.position)
        .filter(|position| *position > last)
        .min()
        .unwrap_or(segment_end);
    #[expect(clippy::cast_precision_loss, reason = "a few seconds")]
    let window = PEAK_WINDOW_SECONDS as f64;
    let mut runs = Vec::new();
    // The next cued cluster's own timestamp, read after a walk.
    let mut read_start: Option<f64> = None;
    for (index, cluster) in cued.iter().enumerate() {
        let seconds = read_start.take().unwrap_or(cluster.seconds);
        let next = cued.get(index + 1);
        let until = next.map_or(clusters_end, |next| next.position);
        let next_seconds = match next {
            Some(next) => Some(next.seconds),
            None => duration_seconds,
        };
        if next_seconds.is_some_and(|next_seconds| next_seconds - seconds <= window) {
            runs.push(ClusterBytes {
                seconds,
                bytes: until.saturating_sub(cluster.position),
            });
        } else {
            let span = ByteSpan {
                from: cluster.position,
                until,
            };
            if !walk(reader, span, segment_end, time_scale, &mut runs)? {
                return Ok(None);
            }
            if let Some(next) = next {
                read_start = cluster_seconds(reader, next.position, segment_end, time_scale)?;
            }
        }
        if runs.len() > MAX_CLUSTERS {
            return Ok(None);
        }
    }
    Ok(Some(runs))
}

/// Where a walk of clusters starts, and the position it stops before.
#[derive(Debug, Clone, Copy)]
struct ByteSpan {
    from: u64,
    until: u64,
}

/// Adds each cluster in `span` to `runs` at its timestamp; `false` when
/// one has an unknown size or no timestamp, or there are too many.
///
/// # Errors
/// Reading fails.
fn walk<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    span: ByteSpan,
    segment_end: u64,
    time_scale: u64,
    runs: &mut Vec<ClusterBytes>,
) -> Result<bool, ProbeError> {
    let mut position = span.from;
    while position < span.until
        && let Ok(Some(header)) = reader.header_at(position, segment_end)
    {
        let Some(size) = header.size else {
            return Ok(false);
        };
        let end = header.data_start.saturating_add(size);
        if header.id == ids::CLUSTER {
            let Some(timestamp) = timestamp(reader, &header, end)? else {
                return Ok(false);
            };
            runs.push(ClusterBytes {
                seconds: seconds_of(timestamp, time_scale),
                bytes: end - header.position,
            });
            if runs.len() > MAX_CLUSTERS {
                return Ok(false);
            }
        }
        if end <= position {
            break;
        }
        position = end;
    }
    Ok(true)
}

/// The timestamp in seconds of the cluster at `position`, if one is
/// there with a timestamp.
///
/// # Errors
/// Reading fails.
fn cluster_seconds<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    position: u64,
    segment_end: u64,
    time_scale: u64,
) -> Result<Option<f64>, ProbeError> {
    let Ok(Some(header)) = reader.header_at(position, segment_end) else {
        return Ok(None);
    };
    let Some(size) = header.size.filter(|_| header.id == ids::CLUSTER) else {
        return Ok(None);
    };
    let end = header.data_start.saturating_add(size);
    let found = timestamp(reader, &header, end)?;
    Ok(found.map(|timestamp| seconds_of(timestamp, time_scale)))
}

/// Each run's bytes spread up to the next run's start; the last one's to
/// `duration_seconds`, else over the previous run's span.
fn spread(runs: &[ClusterBytes], duration_seconds: Option<f64>) -> BitrateBuckets {
    let mut buckets = BitrateBuckets::default();
    let mut span = 0.0;
    for (index, run) in runs.iter().enumerate() {
        let end = match runs.get(index + 1) {
            Some(next) => next.seconds,
            None => duration_seconds
                .filter(|end| *end > run.seconds)
                .unwrap_or(run.seconds + span),
        };
        span = end - run.seconds;
        buckets.spread(run.seconds, end, run.bytes);
    }
    buckets
}

/// Segment timestamp units in seconds.
#[expect(clippy::cast_precision_loss, reason = "a whole second is enough")]
fn seconds_of(timestamp: u64, time_scale: u64) -> f64 {
    timestamp as f64 * time_scale as f64 / 1e9
}

/// The cluster's `Timestamp`, among its first children.
///
/// # Errors
/// Reading fails.
pub fn timestamp<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    cluster: &ElementHeader,
    end: u64,
) -> Result<Option<u64>, ProbeError> {
    let mut position = cluster.data_start;
    for _ in 0..TIMESTAMP_SEARCH {
        let Ok(Some(child)) = reader.header_at(position, end) else {
            return Ok(None);
        };
        if child.id == ids::CLUSTER_TIMESTAMP {
            return Ok(Some(element::unsigned(&reader.data(&child, 8)?)));
        }
        let Some(size) = child.size else {
            return Ok(None);
        };
        position = child.data_start.saturating_add(size);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use crate::bitrate_buckets::BitrateBuckets;
    use crate::matroska::cue_points::CuePoints;
    use crate::matroska::cue_points::CuePosition;
    use crate::matroska::ebml_reader::EbmlReader;
    use crate::matroska::segment_layout::SegmentLayout;
    use std::io::Cursor;

    /// An element with an 8-byte size.
    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        let size = u64::try_from(payload.len()).expect("small") | (1 << 56);
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    /// A cluster at `millis` with `filler` bytes of blocks (a Void).
    fn cluster(millis: u16, filler: usize, timestamp_first: bool) -> Vec<u8> {
        let timestamp = [0xE7, 0x82, (millis >> 8) as u8, (millis & 0xFF) as u8];
        let void = element(&[0xEC], &vec![0; filler]);
        let payload = if timestamp_first {
            [timestamp.as_slice(), &void].concat()
        } else {
            [void.as_slice(), &timestamp].concat()
        };
        element(&[0x1F, 0x43, 0xB6, 0x75], &payload)
    }

    fn buckets(bytes: &[u8]) -> Option<i64> {
        peak_with(bytes, None)
    }

    fn peak_with(bytes: &[u8], duration: Option<f64>) -> Option<i64> {
        let mut cursor = Cursor::new(bytes.to_vec());
        let length = u64::try_from(bytes.len()).expect("small");
        let mut reader = EbmlReader::new(&mut cursor, length);
        let found =
            super::cluster_buckets(&mut reader, 0, length, 1_000_000, duration).expect("reads");
        found.and_then(|buckets| buckets.peak())
    }

    #[test]
    fn the_last_cluster_lasts() {
        // Two-second clusters of 2000 bytes; the last one runs to the end.
        let mut file = Vec::new();
        for start in 0..5_u16 {
            file.extend(cluster(start * 2000, 2_000 - 25, true));
        }
        let steady = Some(1_000 * 8);
        assert_eq!(
            peak_with(&file, Some(10.0)),
            steady,
            "to the segment's duration"
        );
        assert_eq!(peak_with(&file, None), steady, "over the previous span");
        assert_eq!(
            peak_with(&file, Some(3.0)),
            steady,
            "a duration before it is ignored"
        );
    }

    #[test]
    fn clusters_by_timestamp() {
        let mut file = Vec::new();
        for second in 0..10_u16 {
            let filler = if second == 6 { 9_000 } else { 1_000 };
            file.extend(cluster(second * 1000, filler, second % 2 == 0));
        }
        file.extend(element(&[0x1C, 0x53, 0xBB, 0x6B], &[0; 50]));
        let overhead = 12 + 4 + 9;
        let quiet = 1_000 + overhead;
        let busy = 9_000 + overhead;
        let expected = i64::from((4 * quiet + busy) * 8 / 5);
        assert_eq!(buckets(&file), Some(expected), "Cues skipped");
    }

    #[test]
    fn unmeasurable() {
        let mut no_timestamp = Vec::new();
        for _ in 0..6 {
            no_timestamp.extend(element(
                &[0x1F, 0x43, 0xB6, 0x75],
                &element(&[0xEC], &[0; 10]),
            ));
        }
        assert_eq!(buckets(&no_timestamp), None);
        let mut unknown_size = cluster(0, 10, true);
        unknown_size[4..12].copy_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(buckets(&unknown_size), None, "a live recording");
    }

    /// Ten one-second clusters, the seventh a burst, and where each starts.
    fn ten_clusters() -> (Vec<u8>, Vec<u64>) {
        let mut file = Vec::new();
        let mut positions = Vec::new();
        for second in 0..10_u16 {
            positions.push(u64::try_from(file.len()).expect("small"));
            let filler = if second == 6 { 9_000 } else { 1_000 };
            file.extend(cluster(second * 1000, filler, true));
        }
        (file, positions)
    }

    /// Video cues at `seconds`, in the clusters starting then.
    fn cues_at(positions: &[u64], seconds: &[usize]) -> CuePoints {
        let mut found = Vec::new();
        for second in seconds {
            found.push(CuePosition {
                track: 1,
                time: u64::try_from(*second * 1000).expect("small"),
                cluster: Some(positions[*second]),
                relative: None,
            });
        }
        CuePoints::from_positions(found)
    }

    /// The buckets of `bytes` (clusters from 0 to the end, ten seconds
    /// long), through the Cues when they serve, else walked.
    fn measured(bytes: &[u8], cues: &CuePoints) -> Option<BitrateBuckets> {
        let mut cursor = Cursor::new(bytes.to_vec());
        let length = u64::try_from(bytes.len()).expect("small");
        let mut reader = EbmlReader::new(&mut cursor, length);
        let layout = SegmentLayout {
            segment_end: length,
            first_cluster: Some(0),
            ..SegmentLayout::default()
        };
        super::buckets(&mut reader, &layout, cues, 1_000_000, Some(10.0)).expect("reads")
    }

    #[test]
    fn cues_on_every_cluster_measure_without_reading_them() {
        let (file, positions) = ten_clusters();
        let walked = measured(&file, &CuePoints::default());
        assert!(
            walked.as_ref().and_then(|buckets| buckets.peak()).is_some(),
            "walked: {walked:?}"
        );
        let every: Vec<usize> = (0..10).collect();
        let cues = cues_at(&positions, &every);
        assert_eq!(measured(&file, &cues), walked, "the same runs");
        // The clusters' bytes are not read: zeroed, the walk finds none.
        let blank = vec![0_u8; file.len()];
        assert_eq!(measured(&blank, &cues), walked, "from the Cues alone");
        assert_eq!(
            measured(&blank, &CuePoints::default()),
            Some(BitrateBuckets::default()),
            "a walk of zeroes finds no cluster"
        );
    }

    #[test]
    fn sparse_cues_walk_their_long_runs() {
        let (file, positions) = ten_clusters();
        let peak = |buckets: Option<BitrateBuckets>| buckets.and_then(|buckets| buckets.peak());
        let walked = peak(measured(&file, &CuePoints::default()));
        // Cued at 0 and 8 s: the eight seconds between them (the burst
        // among them) are walked, the last two come from the Cues.
        let cues = cues_at(&positions, &[0, 8]);
        let mut tail_blank = file.clone();
        let tail = usize::try_from(positions[8]).expect("small");
        tail_blank[tail..].fill(0);
        assert_eq!(peak(measured(&tail_blank, &cues)), walked, "the burst kept");
        // Cues that miss the first cluster are not used.
        let late = cues_at(&positions, &[3, 4, 5]);
        assert_eq!(peak(measured(&file, &late)), walked, "walked");
        assert_eq!(
            measured(&tail_blank, &late),
            measured(&tail_blank, &CuePoints::default()),
            "walked, the zeroes too"
        );
    }
}
