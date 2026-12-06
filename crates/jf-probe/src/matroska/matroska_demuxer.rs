//! `MatroskaDemuxer`: a Matroska/WebM file's frames in file order
//! (ffmpeg's `matroska_parse_cluster` and `matroska_parse_block`), with
//! seeking to the cluster before a time.

use std::collections::VecDeque;
use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::block_header;
use crate::matroska::block_header::BlockHeader;
use crate::matroska::cluster_sizes;
use crate::matroska::content_encoding::ContentEncoding;
use crate::matroska::cue_points;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::ebml_reader::MATROSKA;
use crate::matroska::element;
use crate::matroska::ids;
use crate::matroska::lacing::Laces;
use crate::matroska::matroska_stream::MatroskaStream;
use crate::matroska::matroska_stream::StreamSource;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::segment_layout::SegmentLayout;
use crate::packet::DemuxStream;
use crate::packet::Packet;

/// The largest header element read.
const ELEMENT_LIMIT: u64 = 64 * 1024 * 1024;
/// The largest block read.
const BLOCK_LIMIT: u64 = 256 * 1024 * 1024;

/// What a track's blocks need to become packets.
#[derive(Debug, Clone)]
struct TrackState {
    number: u64,
    stream: usize,
    encoding: ContentEncoding,
    /// `DefaultDuration` in segment timestamp units (0 when absent).
    default_duration: i64,
    /// `TrackTimestampScale`.
    time_scale: f64,
    /// In the stream's time base.
    codec_delay: i64,
}

/// The cluster being read.
#[derive(Debug, Clone, Copy)]
struct OpenCluster {
    end: u64,
    unknown_size: bool,
    timestamp: Option<u64>,
}

/// Reads a Matroska file's frames.
#[derive(Debug)]
pub struct MatroskaDemuxer<R> {
    reader: R,
    file_size: u64,
    layout: SegmentLayout,
    /// Nanoseconds per segment timestamp unit.
    time_scale: u64,
    streams: Vec<DemuxStream>,
    tracks: Vec<TrackState>,
    position: u64,
    cluster: Option<OpenCluster>,
    queue: VecDeque<Packet>,
    /// Whether `tracks` holds only the selected streams' tracks, so other
    /// blocks are skipped before their data is read.
    selective: bool,
}

impl<R: Read + Seek> MatroskaDemuxer<R> {
    /// Reads the file's header, ready to read from the first cluster.
    ///
    /// # Errors
    /// Reading fails or the header is invalid.
    pub fn open(mut reader: R, file_size: u64) -> Result<Self, ProbeError> {
        let mut ebml = EbmlReader::new(&mut reader, file_size);
        let layout = SegmentLayout::read(&mut ebml)?;
        let time_scale = match layout.first(ids::INFO) {
            Some(info) => {
                let data = ebml.data(info, ELEMENT_LIMIT)?;
                let children = element::elements(&data)?;
                element::last(&children, ids::TIMESTAMP_SCALE).map_or(1_000_000, element::unsigned)
            }
            None => 1_000_000,
        }
        .max(1);
        let mut streams = Vec::new();
        let mut tracks = Vec::new();
        if let Some(header) = layout.first(ids::TRACKS) {
            let data = ebml.data(header, ELEMENT_LIMIT)?;
            for entry in element::elements(&data)? {
                if entry.id != ids::TRACK_ENTRY {
                    continue;
                }
                let track = MatroskaTrack::parse(entry.data)?;
                if let Some(stream) = MatroskaStream::of_track(streams.len(), &track, time_scale) {
                    tracks.push(track_state(&track, &stream, time_scale));
                    streams.push(DemuxStream {
                        index: streams.len(),
                        time_base: stream.time_base,
                        codec_private: track.codec_private,
                    });
                }
            }
        }
        let position = layout.first_cluster.unwrap_or(layout.segment_end);
        Ok(Self {
            reader,
            file_size,
            layout,
            time_scale,
            streams,
            tracks,
            position,
            cluster: None,
            queue: VecDeque::new(),
            selective: false,
        })
    }

    /// Reads only the packets of `streams` (ffprobe indexes) from here on:
    /// other blocks are skipped after reading their track number.
    pub fn select_streams(&mut self, streams: &[usize]) {
        self.tracks.retain(|track| streams.contains(&track.stream));
        self.queue
            .retain(|packet| streams.contains(&packet.stream_index));
        self.selective = true;
    }

    /// The streams made from tracks, by ffprobe index.
    #[must_use]
    pub fn streams(&self) -> &[DemuxStream] {
        &self.streams
    }

    /// Nanoseconds per segment timestamp unit (`TimestampScale`).
    #[must_use]
    pub fn time_scale(&self) -> u64 {
        self.time_scale
    }

    /// Moves to the last cluster starting at or before `time` (segment
    /// timestamp units): through the Cues of `stream`'s track when they
    /// give cluster positions, else by stepping over cluster headers.
    ///
    /// # Errors
    /// Reading fails.
    pub fn seek(&mut self, stream: usize, time: u64) -> Result<(), ProbeError> {
        self.queue.clear();
        self.cluster = None;
        let first = self.layout.first_cluster.unwrap_or(self.layout.segment_end);
        let track = self
            .tracks
            .iter()
            .find(|track| track.stream == stream)
            .map(|track| track.number);
        let mut ebml = EbmlReader::new(&mut self.reader, self.file_size);
        let cues = match track {
            Some(number) => {
                cue_points::cue_positions(&mut ebml, &self.layout, number).unwrap_or_default()
            }
            None => Vec::new(),
        };
        let cued = cues
            .iter()
            .filter(|cue| cue.time <= time)
            .filter_map(|cue| cue.cluster)
            .max();
        self.position = match cued {
            Some(cluster) => cluster.max(first),
            None => cluster_before(&mut ebml, first, self.layout.segment_end, time)?,
        };
        Ok(())
    }

    /// The next frame in file order; `None` at the end of the segment.
    ///
    /// # Errors
    /// Reading fails, a block is invalid, or a track's encoding is
    /// unsupported.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, ProbeError> {
        loop {
            if let Some(packet) = self.queue.pop_front() {
                return Ok(Some(packet));
            }
            if !self.step()? {
                return Ok(None);
            }
        }
    }

    /// Reads the next element; `false` at the end of the segment.
    fn step(&mut self) -> Result<bool, ProbeError> {
        let segment_end = self.layout.segment_end;
        let mut ebml = EbmlReader::new(&mut self.reader, self.file_size);
        let Some(mut cluster) = self.cluster else {
            let Some(header) = ebml.header_at(self.position, segment_end)? else {
                return Ok(false);
            };
            if header.id == ids::CLUSTER {
                self.cluster = Some(OpenCluster {
                    end: header.end(segment_end),
                    unknown_size: header.size.is_none(),
                    timestamp: None,
                });
                self.position = header.data_start;
                return Ok(true);
            }
            let Some(size) = header.size else {
                return Ok(false);
            };
            self.position = header.data_start.saturating_add(size);
            return Ok(true);
        };
        let child = ebml.header_at(self.position, cluster.end)?;
        let Some(child) =
            child.filter(|child| !(cluster.unknown_size && ids::LEVEL_ONE.contains(&child.id)))
        else {
            // The cluster ended (an unknown-size one at the next top-level
            // element, which is read next).
            self.cluster = None;
            if !cluster.unknown_size {
                self.position = cluster.end;
            }
            return Ok(true);
        };
        let Some(size) = child.size else {
            return Err(ProbeError::invalid(
                MATROSKA,
                "unknown-size element in a cluster",
            ));
        };
        match child.id {
            ids::CLUSTER_TIMESTAMP => {
                cluster.timestamp = Some(element::unsigned(&ebml.data(&child, 8)?));
                self.cluster = Some(cluster);
            }
            ids::SIMPLE_BLOCK => {
                if !self.selective || is_selected(&mut ebml, &self.tracks, &child)? {
                    let data = ebml.data(&child, BLOCK_LIMIT)?;
                    let block = Block::simple(data);
                    block.packets(&self.tracks, cluster.timestamp, &mut self.queue)?;
                }
            }
            ids::BLOCK_GROUP => {
                if (!self.selective || group_is_selected(&mut ebml, &self.tracks, &child)?)
                    && let Some(block) = Block::of_group(&mut ebml, &child)?
                {
                    block.packets(&self.tracks, cluster.timestamp, &mut self.queue)?;
                }
            }
            _ => {}
        }
        self.position = child.data_start.saturating_add(size);
        Ok(true)
    }
}

/// A track's state from its entry and stream.
fn track_state(track: &MatroskaTrack, stream: &MatroskaStream, time_scale: u64) -> TrackState {
    let (codec_delay, track_scale) = match stream.source {
        StreamSource::Track {
            codec_delay,
            time_scale,
            ..
        } => (codec_delay, time_scale),
        StreamSource::Attachment { .. } => (0, 1.0),
    };
    TrackState {
        number: track.number,
        stream: stream.info.index,
        encoding: track.content_encoding.clone(),
        default_duration: i64::try_from(track.default_duration / time_scale).unwrap_or(0),
        time_scale: track_scale,
        codec_delay,
    }
}

/// Whether the block `block` (a `SimpleBlock` or `Block`) belongs to one
/// of `tracks`, from its track number; a header that does not parse
/// counts as selected, so reading it reports the error.
fn is_selected<R: Read + Seek>(
    ebml: &mut EbmlReader<'_, R>,
    tracks: &[TrackState],
    block: &ElementHeader,
) -> Result<bool, ProbeError> {
    let length = block.size.unwrap_or(0).min(block_header::MAX_LENGTH);
    let head = ebml.read_at(block.data_start, length)?;
    Ok(match element::vint(&head) {
        Some((number, _)) => tracks.iter().any(|track| track.number == number),
        None => true,
    })
}

/// Whether the `Block` of the block group `group` is selected (a group
/// without one is skipped).
fn group_is_selected<R: Read + Seek>(
    ebml: &mut EbmlReader<'_, R>,
    tracks: &[TrackState],
    group: &ElementHeader,
) -> Result<bool, ProbeError> {
    for child in ebml.children(group)? {
        if child.id == ids::BLOCK {
            return is_selected(ebml, tracks, &child);
        }
    }
    Ok(false)
}

/// The position of the last cluster whose timestamp is at or before
/// `time`, stepping over cluster headers from `first`.
fn cluster_before<R: Read + Seek>(
    ebml: &mut EbmlReader<'_, R>,
    first: u64,
    segment_end: u64,
    time: u64,
) -> Result<u64, ProbeError> {
    let mut found = first;
    let mut position = first;
    while let Ok(Some(header)) = ebml.header_at(position, segment_end) {
        let Some(size) = header.size else { break };
        if header.id == ids::CLUSTER {
            let end = header.data_start.saturating_add(size);
            if let Some(timestamp) = cluster_sizes::timestamp(ebml, &header, end)? {
                if timestamp > time {
                    break;
                }
                found = header.position;
            }
        }
        position = header.data_start.saturating_add(size);
    }
    Ok(found)
}

/// A block's data and what its group adds.
struct Block {
    data: Vec<u8>,
    /// `Some` for a block in a group: whether it has no references.
    group_keyframe: Option<bool>,
    /// `BlockDuration`, in track timestamp units.
    duration: Option<i64>,
}

impl Block {
    fn simple(data: Vec<u8>) -> Self {
        Self {
            data,
            group_keyframe: None,
            duration: None,
        }
    }

    /// The `Block` of a `BlockGroup` with its references and duration.
    fn of_group<R: Read + Seek>(
        ebml: &mut EbmlReader<'_, R>,
        group: &ElementHeader,
    ) -> Result<Option<Self>, ProbeError> {
        let mut block = None;
        let mut referenced = false;
        let mut duration = None;
        for child in ebml.children(group)? {
            match child.id {
                ids::BLOCK => block = Some(ebml.data(&child, BLOCK_LIMIT)?),
                ids::REFERENCE_BLOCK => referenced = true,
                ids::BLOCK_DURATION => {
                    duration = i64::try_from(element::unsigned(&ebml.data(&child, 8)?)).ok();
                }
                _ => {}
            }
        }
        Ok(block.map(|data| Self {
            data,
            group_keyframe: Some(!referenced),
            duration,
        }))
    }

    /// Queues the block's frames as packets of their stream; blocks of
    /// tracks without a stream are dropped.
    fn packets(
        self,
        tracks: &[TrackState],
        cluster_time: Option<u64>,
        queue: &mut VecDeque<Packet>,
    ) -> Result<(), ProbeError> {
        let invalid = || ProbeError::invalid(MATROSKA, "invalid block");
        let header = BlockHeader::parse(&self.data).ok_or_else(invalid)?;
        let Some(track) = tracks.iter().find(|track| track.number == header.track) else {
            return Ok(());
        };
        let header_length = usize::try_from(header.length).map_err(|_| invalid())?;
        let flags = self.data[header_length - 1];
        let laces = Laces::parse(flags, &self.data[header_length..]).ok_or_else(invalid)?;
        let count = i64::try_from(laces.sizes.len()).map_err(|_| invalid())?;
        let block_duration = self
            .duration
            .filter(|duration| *duration != 0)
            .unwrap_or(track.default_duration * count);
        let lace_duration = block_duration / count;
        #[expect(clippy::cast_precision_loss, reason = "ffmpeg divides in doubles")]
        #[expect(clippy::cast_possible_truncation, reason = "ffmpeg truncates to int64")]
        let mut pts = cluster_time.map(|time| {
            (time as f64 / track.time_scale) as i64 + i64::from(header.relative) - track.codec_delay
        });
        let keyframe = self.group_keyframe.unwrap_or(header.keyframe);
        let mut start = header_length + laces.header_length;
        for size in laces.sizes {
            let frame = self
                .data
                .get(start..start + size)
                .ok_or_else(invalid)?
                .to_vec();
            start += size;
            queue.push_back(Packet {
                stream_index: track.stream,
                pts,
                dts: None,
                duration: Some(lace_duration).filter(|duration| *duration > 0),
                keyframe,
                data: track.encoding.decode(frame)?,
            });
            pts = pts
                .filter(|_| lace_duration > 0)
                .map(|time| time + lace_duration);
        }
        Ok(())
    }
}
