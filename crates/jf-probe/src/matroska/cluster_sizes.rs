//! The bytes per second of a Matroska file from its clusters' sizes and
//! timestamps, for the peak bitrate (ADR 0019). Each cluster's bytes are
//! spread from its timestamp to the next cluster's (the last one's to the
//! segment's duration, else over the previous cluster's span); only
//! cluster headers and timestamps are read, the blocks are skipped.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::bitrate_buckets::BitrateBuckets;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::element;
use crate::matroska::ids;

/// A file with more clusters than this is not measured.
const MAX_CLUSTERS: usize = 1_000_000;
/// How many children a cluster's timestamp may come after.
const TIMESTAMP_SEARCH: usize = 4;

/// The buckets from the first cluster on; `None` when a cluster has an
/// unknown size or no timestamp (a live recording), or there are too
/// many.
///
/// # Errors
/// Reading fails.
pub fn cluster_buckets<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    first_cluster: u64,
    segment_end: u64,
    time_scale: u64,
    duration_seconds: Option<f64>,
) -> Result<Option<BitrateBuckets>, ProbeError> {
    let mut clusters: Vec<(f64, u64)> = Vec::new();
    let mut position = first_cluster;
    while let Ok(Some(header)) = reader.header_at(position, segment_end) {
        let Some(size) = header.size else {
            return Ok(None);
        };
        let end = header.data_start.saturating_add(size);
        if header.id == ids::CLUSTER {
            let Some(timestamp) = timestamp(reader, &header, end)? else {
                return Ok(None);
            };
            #[expect(clippy::cast_precision_loss, reason = "a whole second is enough")]
            let seconds = timestamp as f64 * time_scale as f64 / 1e9;
            clusters.push((seconds, end - header.position));
            if clusters.len() > MAX_CLUSTERS {
                return Ok(None);
            }
        }
        if end <= position {
            break;
        }
        position = end;
    }
    let mut buckets = BitrateBuckets::default();
    let mut span = 0.0;
    for (index, (start, bytes)) in clusters.iter().enumerate() {
        let end = match clusters.get(index + 1) {
            Some(next) => next.0,
            None => duration_seconds
                .filter(|end| *end > *start)
                .unwrap_or(start + span),
        };
        span = end - start;
        buckets.spread(*start, end, *bytes);
    }
    Ok(Some(buckets))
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
    use std::io::Cursor;

    use super::cluster_buckets;
    use crate::matroska::ebml_reader::EbmlReader;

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
        let found = cluster_buckets(&mut reader, 0, length, 1_000_000, duration).expect("reads");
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
}
