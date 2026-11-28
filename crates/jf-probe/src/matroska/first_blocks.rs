//! `FirstBlocks`: each track's first block time, from the block headers at
//! the start of the clusters (block data is skipped). Like ffmpeg's stream
//! analysis this stops early, so sparse tracks (subtitles) that start later
//! are left out and take the file's start and duration instead.

use std::collections::BTreeMap;
use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::element;
use crate::matroska::ids;

/// Cluster bytes read at most (ffmpeg's default `probesize`).
const BYTE_BUDGET: u64 = 5_000_000;
/// Stream time scanned past the first block, in nanoseconds: about where
/// ffmpeg's analysis ends for audio and video.
const TIME_WINDOW_NS: f64 = 1_000_000_000.0;

/// A block's track and time, in segment timestamp units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockTime {
    pub cluster: u64,
    /// Signed offset from the cluster timestamp.
    pub relative: i16,
    /// Where the frame data starts and its size; `None` for laced blocks
    /// (several frames) or an unknown size.
    pub frame: Option<(u64, u64)>,
}

/// The first block seen for each track number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstBlocks {
    pub by_track: BTreeMap<u64, BlockTime>,
}

impl FirstBlocks {
    /// Scans clusters from `first_cluster` until every track in `tracks`
    /// has a block, or the byte or time budget runs out.
    ///
    /// # Errors
    /// Reading fails. Malformed cluster data ends the scan instead.
    pub fn scan<R: Read + Seek>(
        reader: &mut EbmlReader<'_, R>,
        first_cluster: u64,
        segment_end: u64,
        time_scale: u64,
        tracks: &[u64],
    ) -> Result<Self, ProbeError> {
        let mut found = Self::default();
        let mut first_time: Option<f64> = None;
        let mut position = first_cluster;
        while found.by_track.len() < tracks.len() && position - first_cluster < BYTE_BUDGET {
            let Ok(Some(cluster)) = reader.header_at(position, segment_end) else {
                break;
            };
            if cluster.id != ids::CLUSTER {
                let Some(size) = cluster.size else { break };
                position = cluster.data_start.saturating_add(size);
                continue;
            }
            let (next, within_window) = found.scan_cluster(
                reader,
                &cluster,
                segment_end,
                time_scale,
                tracks,
                &mut first_time,
            )?;
            if !within_window {
                break;
            }
            let Some(next) = next else { break };
            position = next;
        }
        Ok(found)
    }

    /// One cluster's blocks. Returns where the next element starts (`None`
    /// when unknown) and whether the scan is still inside the time window.
    fn scan_cluster<R: Read + Seek>(
        &mut self,
        reader: &mut EbmlReader<'_, R>,
        cluster: &ElementHeader,
        segment_end: u64,
        time_scale: u64,
        tracks: &[u64],
        first_time: &mut Option<f64>,
    ) -> Result<(Option<u64>, bool), ProbeError> {
        let end = cluster.end(segment_end);
        let mut timestamp = None;
        let mut position = cluster.data_start;
        while let Ok(Some(child)) = reader.header_at(position, end) {
            if cluster.size.is_none() && ids::LEVEL_ONE.contains(&child.id) {
                return Ok((Some(child.position), true));
            }
            let block = match child.id {
                ids::CLUSTER_TIMESTAMP => {
                    timestamp = Some(element::unsigned(&reader.data(&child, 8)?));
                    None
                }
                ids::SIMPLE_BLOCK => Some(child),
                ids::BLOCK_GROUP => reader
                    .children(&child)
                    .ok()
                    .and_then(|children| children.into_iter().find(|inner| inner.id == ids::BLOCK)),
                _ => None,
            };
            if let (Some(block), Some(cluster_time)) = (block, timestamp)
                && let Some(header) = block_header(&reader.read_at(block.data_start, 11)?)
            {
                let BlockHeader {
                    track,
                    relative,
                    length,
                    laced,
                } = header;
                #[expect(clippy::cast_precision_loss, reason = "a time window, not a timestamp")]
                let time = (cluster_time as f64 + f64::from(relative)) * time_scale as f64;
                let first = *first_time.get_or_insert(time);
                if time - first > TIME_WINDOW_NS {
                    return Ok((None, false));
                }
                if tracks.contains(&track) {
                    let frame = block
                        .size
                        .filter(|size| !laced && *size > length)
                        .map(|size| (block.data_start + length, size - length));
                    self.by_track.entry(track).or_insert(BlockTime {
                        cluster: cluster_time,
                        relative,
                        frame,
                    });
                    if self.by_track.len() == tracks.len() {
                        return Ok((None, true));
                    }
                }
            }
            let Some(size) = child.size else {
                return Ok((None, true));
            };
            position = child.data_start.saturating_add(size);
        }
        Ok((cluster.size.map(|_| end), true))
    }
}

/// The start of a block: track number, relative timestamp and flags.
struct BlockHeader {
    track: u64,
    relative: i16,
    /// Bytes before the frame data.
    length: u64,
    laced: bool,
}

fn block_header(head: &[u8]) -> Option<BlockHeader> {
    let (track, length) = element::vint(head)?;
    let bytes = head.get(length..length + 3)?;
    Some(BlockHeader {
        track,
        relative: i16::from_be_bytes([bytes[0], bytes[1]]),
        length: u64::try_from(length + 3).ok()?,
        laced: (bytes[2] >> 1) & 3 != 0,
    })
}
