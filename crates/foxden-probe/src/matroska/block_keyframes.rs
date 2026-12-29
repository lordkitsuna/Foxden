//! A track's keyframe times from its blocks, for files without `Cues`: a
//! `SimpleBlock` with the keyframe flag, or a `BlockGroup` without a
//! `ReferenceBlock`. Only block headers are read; frame data is skipped.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::block_header;
use crate::matroska::block_header::BlockHeader;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::element;
use crate::matroska::ids;

/// Cluster children read at most (a few hours of video and audio blocks
/// at their smallest).
const MAX_CHILDREN: usize = 20_000_000;

/// The keyframe times of `track` in segment timestamp units, in file
/// order. Unreadable cluster data ends the walk with what was found.
///
/// # Errors
/// Reading fails.
pub fn keyframe_times<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    first_cluster: u64,
    segment_end: u64,
    track: u64,
) -> Result<Vec<i64>, ProbeError> {
    let mut walk = Walk {
        track,
        times: Vec::new(),
        children: 0,
    };
    let mut position = first_cluster;
    while let Ok(Some(header)) = reader.header_at(position, segment_end) {
        let next = if header.id == ids::CLUSTER {
            walk.cluster(reader, &header, segment_end)?
        } else {
            header
                .size
                .map(|size| header.data_start.saturating_add(size))
        };
        match next {
            Some(next) if next > position => position = next,
            _ => break,
        }
    }
    Ok(walk.times)
}

/// The walk's state.
struct Walk {
    track: u64,
    times: Vec<i64>,
    children: usize,
}

impl Walk {
    /// One cluster's keyframes; returns where the next top-level element
    /// starts, `None` when unknown.
    fn cluster<R: Read + Seek>(
        &mut self,
        reader: &mut EbmlReader<'_, R>,
        cluster: &ElementHeader,
        segment_end: u64,
    ) -> Result<Option<u64>, ProbeError> {
        let end = cluster.end(segment_end);
        let mut timestamp = None;
        let mut position = cluster.data_start;
        while let Ok(Some(child)) = reader.header_at(position, end) {
            if cluster.size.is_none() && ids::LEVEL_ONE.contains(&child.id) {
                return Ok(Some(child.position));
            }
            self.children += 1;
            if self.children > MAX_CHILDREN {
                return Ok(None);
            }
            match child.id {
                ids::CLUSTER_TIMESTAMP => {
                    timestamp = Some(element::unsigned(&reader.data(&child, 8)?));
                }
                ids::SIMPLE_BLOCK => {
                    let header = BlockHeader::parse(
                        &reader.read_at(child.data_start, block_header::MAX_LENGTH)?,
                    );
                    self.add(timestamp, header.filter(|header| header.keyframe));
                }
                ids::BLOCK_GROUP => {
                    let header = group_keyframe(reader, &child, end)?;
                    self.add(timestamp, header);
                }
                _ => {}
            }
            let Some(size) = child.size else {
                return Ok(None);
            };
            position = child.data_start.saturating_add(size);
        }
        Ok(cluster.size.map(|_| end))
    }

    fn add(&mut self, timestamp: Option<u64>, header: Option<BlockHeader>) {
        if let (Some(timestamp), Some(header)) = (timestamp, header)
            && header.track == self.track
        {
            let base = i64::try_from(timestamp).unwrap_or(i64::MAX);
            self.times
                .push(base.saturating_add(i64::from(header.relative)));
        }
    }
}

/// The group's block header when the group holds a keyframe (no
/// `ReferenceBlock`); `cluster_end` is where its cluster ends.
fn group_keyframe<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    group: &ElementHeader,
    cluster_end: u64,
) -> Result<Option<BlockHeader>, ProbeError> {
    let Ok(children) = reader.children(group, cluster_end) else {
        return Ok(None);
    };
    if children
        .iter()
        .any(|child| child.id == ids::REFERENCE_BLOCK)
    {
        return Ok(None);
    }
    let Some(block) = children.iter().find(|child| child.id == ids::BLOCK) else {
        return Ok(None);
    };
    let head = reader.read_at(block.data_start, block_header::MAX_LENGTH)?;
    Ok(BlockHeader::parse(&head))
}

#[cfg(test)]
mod tests {
    use crate::matroska::ebml_reader::EbmlReader;
    use std::io::Cursor;

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.push(0x80 | u8::try_from(payload.len()).expect("small element"));
        bytes.extend_from_slice(payload);
        bytes
    }

    fn simple_block(track: u8, relative: i16, flags: u8) -> Vec<u8> {
        let mut payload = vec![0x80 | track];
        payload.extend_from_slice(&relative.to_be_bytes());
        payload.extend_from_slice(&[flags, 0, 0, 0]);
        element(&[0xA3], &payload)
    }

    fn group(track: u8, relative: i16, referenced: bool) -> Vec<u8> {
        let mut block = vec![0x80 | track];
        block.extend_from_slice(&relative.to_be_bytes());
        block.extend_from_slice(&[0, 0, 0]);
        let mut payload = element(&[0xA1], &block);
        if referenced {
            payload.extend(element(&[0xFB], &[0xFE]));
        }
        element(&[0xA0], &payload)
    }

    fn cluster(timestamp: u8, blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut payload = element(&[0xE7], &[timestamp]);
        for block in blocks {
            payload.extend_from_slice(block);
        }
        element(&[0x1F, 0x43, 0xB6, 0x75], &payload)
    }

    #[test]
    fn keyframe_flags_and_groups_without_references() {
        let mut bytes = cluster(
            0,
            &[
                simple_block(1, 0, 0x80),
                simple_block(2, 0, 0x80),
                simple_block(1, 4, 0x00),
            ],
        );
        bytes.extend(cluster(
            100,
            &[
                group(1, -2, false),
                group(1, 3, true),
                simple_block(1, 7, 0x80),
            ],
        ));
        let mut cursor = Cursor::new(bytes.clone());
        let mut reader = EbmlReader::new(&mut cursor, bytes.len() as u64);
        let times = super::keyframe_times(&mut reader, 0, bytes.len() as u64, 1).expect("walk");
        assert_eq!(times, [0, 98, 107]);
    }
}
