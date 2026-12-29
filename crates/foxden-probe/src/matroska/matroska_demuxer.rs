//! `MatroskaDemuxer`: a Matroska/WebM file's frames in file order
//! (ffmpeg's `matroska_parse_cluster` and `matroska_parse_block`), with
//! seeking to the cluster before a time.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::audio::Ac3Frame;
use crate::matroska::block_header;
use crate::matroska::block_header::BlockHeader;
use crate::matroska::cluster_sizes;
use crate::matroska::content_encoding;
use crate::matroska::content_encoding::ContentEncoding;
use crate::matroska::cue_points::CuePoints;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::ebml_reader::MATROSKA;
use crate::matroska::element;
use crate::matroska::ids;
use crate::matroska::lacing::Laces;
use crate::matroska::matroska_stream::MatroskaStream;
use crate::matroska::matroska_stream::StreamSource;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::matroska_track::TYPE_SUBTITLE;
use crate::matroska::packet_queue::FrameTime;
use crate::matroska::packet_queue::Hold;
use crate::matroska::packet_queue::PacketQueue;
use crate::matroska::segment_layout::SegmentLayout;
use crate::mpeg_audio_header::MpegAudioHeader;
use crate::packet::DemuxStream;
use crate::packet::Packet;

/// The largest header element read.
const ELEMENT_LIMIT: u64 = 64 * 1024 * 1024;
/// The largest block read.
const BLOCK_LIMIT: u64 = 256 * 1024 * 1024;
/// The most bytes queued while frames wait for their track's next block;
/// past it they are timed without it.
const HOLD_LIMIT: usize = 64 * 1024 * 1024;

/// What a track's blocks need to become packets.
#[derive(Debug, Clone)]
struct TrackState {
    number: u64,
    stream: usize,
    encoding: ContentEncoding,
    /// `DefaultDuration` in nanoseconds (0 when absent).
    default_duration: u64,
    /// The segment's nanoseconds per timestamp unit.
    segment_time_scale: u64,
    /// `TrackTimestampScale`.
    time_scale: f64,
    /// In the stream's time base.
    codec_delay: i64,
    /// A subtitle track (every block a keyframe).
    subtitle: bool,
    /// How long the codec's frames are.
    frame_length: FrameLength,
    /// The laced block without a duration that waits for the track's
    /// next block.
    held: Option<HeldBlock>,
    /// The last block whose frames got times from a duration or a gap.
    previous: Option<LaceSpan>,
}

/// How long a codec's frames are, for laced frames no later block times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameLength {
    /// 1024 samples at the track's sampling frequency (AAC).
    Aac {
        sample_rate: u64,
    },
    /// From the frame's header (MPEG audio).
    MpegAudio,
    /// From the frame's sync frame header (AC-3, E-AC-3).
    Ac3,
    Unknown,
}

/// A frame's samples (per channel) at its sample rate.
#[derive(Debug, Clone, Copy)]
struct FrameSamples {
    samples: u64,
    sample_rate: u64,
}

/// A laced block that neither a `BlockDuration` nor a `DefaultDuration`
/// times: its frames wait in the queue for the track's next block.
#[derive(Debug, Clone, Copy)]
struct HeldBlock {
    /// The first frame's time.
    start: i64,
    frames: i128,
    /// The frames' span from the codec's frame length, when known.
    codec_span: Option<i128>,
}

/// A block's span (track timestamp units) over its frames.
#[derive(Debug, Clone, Copy)]
struct LaceSpan {
    span: i128,
    frames: i128,
}

/// A cluster a cue points into.
#[derive(Debug, Clone, Copy)]
struct CuedCluster {
    position: u64,
    data_start: u64,
    end: u64,
    timestamp: Option<u64>,
}

/// A cluster `seek` stepped over, with its timestamp.
#[derive(Debug, Clone, Copy)]
struct WalkedCluster {
    position: u64,
    timestamp: u64,
}

/// The clusters seeking without Cues has stepped over, so a later seek
/// goes on from the last one known instead of from the first cluster.
#[derive(Debug, Clone)]
struct WalkedClusters {
    /// The clusters with a timestamp, in file order.
    clusters: Vec<WalkedCluster>,
    /// Where the walk goes on; `None` once it reached the end (or an
    /// element of unknown size).
    next: Option<u64>,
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
    queue: PacketQueue,
    /// Whether `tracks` holds only the selected streams' tracks, so other
    /// blocks are skipped before their data is read.
    selective: bool,
    /// The segment's `WritingApp`.
    writing_app: Option<String>,
    /// The `Cues`, read at the first seek or cued read (unreadable ones
    /// count as none).
    cues: Option<CuePoints>,
    walked: WalkedClusters,
}

impl<R: Read + Seek> MatroskaDemuxer<R> {
    /// Reads the file's header, ready to read from the first cluster.
    ///
    /// # Errors
    /// Reading fails or the header is invalid.
    pub fn open(mut reader: R, file_size: u64) -> Result<Self, ProbeError> {
        let mut ebml = EbmlReader::new(&mut reader, file_size);
        let layout = SegmentLayout::read(&mut ebml)?;
        let (time_scale, writing_app) = match layout.first(ids::INFO) {
            Some(info) => {
                let data = ebml.data(info, ELEMENT_LIMIT)?;
                let children = element::elements(&data)?;
                (
                    element::last(&children, ids::TIMESTAMP_SCALE)
                        .map_or(1_000_000, element::unsigned),
                    element::last(&children, ids::WRITING_APP).map(element::text),
                )
            }
            None => (1_000_000, None),
        };
        // ffmpeg's default for a zero scale, as the probe's.
        let time_scale = if time_scale == 0 {
            1_000_000
        } else {
            time_scale
        };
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
        let walked = WalkedClusters::new(position);
        Ok(Self {
            reader,
            file_size,
            layout,
            time_scale,
            streams,
            tracks,
            position,
            cluster: None,
            queue: PacketQueue::default(),
            selective: false,
            writing_app,
            cues: None,
            walked,
        })
    }

    /// Reads only the packets of `streams` (ffprobe indexes) from here on:
    /// other blocks are skipped after reading their track number.
    pub fn select_streams(&mut self, streams: &[usize]) {
        self.tracks.retain(|track| streams.contains(&track.stream));
        self.queue.retain_streams(streams);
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
    /// give cluster positions, else by stepping over cluster headers
    /// (from the last cluster an earlier seek stepped over, when that one
    /// is not past `time`).
    ///
    /// # Errors
    /// Reading fails.
    pub fn seek(&mut self, stream: usize, time: u64) -> Result<(), ProbeError> {
        self.queue.clear();
        self.forget_held();
        self.cluster = None;
        let first = self.layout.first_cluster.unwrap_or(self.layout.segment_end);
        let track = self
            .tracks
            .iter()
            .find(|track| track.stream == stream)
            .map(|track| track.number);
        let cued = match track {
            Some(number) => {
                let cues = loaded_cues(
                    &mut self.cues,
                    &mut self.reader,
                    self.file_size,
                    &self.layout,
                );
                cues.of_track(number)
                    .filter(|cue| cue.time <= time)
                    .filter_map(|cue| cue.cluster)
                    .max()
            }
            None => None,
        };
        self.position = match cued {
            Some(cluster) => cluster.max(first),
            None => {
                let mut ebml = EbmlReader::new(&mut self.reader, self.file_size);
                self.walked
                    .cluster_before(&mut ebml, first, self.layout.segment_end, time)?
            }
        };
        Ok(())
    }

    /// Reads the selected streams' blocks through the `Cues` alone, when
    /// they index every block of those tracks: each selected track is a
    /// subtitle track the file's cues point into block by block
    /// (`CueRelativePosition`), and mkvmerge wrote the file (it indexes
    /// every keyframe, and every subtitle block is one). The packets are
    /// then queued in file order and `next_packet` ends after them;
    /// returns `false`, reading nothing more, when the cues cannot be
    /// trusted, and `next_packet` walks the clusters. A file whose
    /// subtitle blocks lie between its video's is otherwise read nearly
    /// in full.
    ///
    /// # Errors
    /// Reading fails or a cued block is invalid.
    pub fn read_through_cues(&mut self) -> Result<bool, ProbeError> {
        // mkvmerge names itself, or writes `no_variable_data` in place of
        // its name when run with `--engage no_variable_data`.
        let by_mkvmerge = self
            .writing_app
            .as_deref()
            .is_some_and(|app| app.starts_with("mkvmerge") || app == "no_variable_data");
        if !self.selective
            || !by_mkvmerge
            || self.tracks.is_empty()
            || self.tracks.iter().any(|track| !track.subtitle)
        {
            return Ok(false);
        }
        let cues = loaded_cues(
            &mut self.cues,
            &mut self.reader,
            self.file_size,
            &self.layout,
        );
        let mut blocks: Vec<(u64, u64)> = Vec::new();
        for track in &self.tracks {
            let mut track_cues = cues.of_track(track.number).peekable();
            if track_cues.peek().is_none() {
                return Ok(false);
            }
            for cue in track_cues {
                let (Some(cluster), Some(relative)) = (cue.cluster, cue.relative) else {
                    return Ok(false);
                };
                blocks.push((cluster, relative));
            }
        }
        self.forget_held();
        let mut ebml = EbmlReader::new(&mut self.reader, self.file_size);
        blocks.sort_unstable();
        blocks.dedup();
        let segment_end = self.layout.segment_end;
        let mut queue = PacketQueue::default();
        let mut open: Option<CuedCluster> = None;
        for (cluster, relative) in blocks {
            let current = match open {
                Some(known) if known.position == cluster => known,
                _ => {
                    let Some(header) = ebml.header_at(cluster, segment_end)? else {
                        return Ok(false);
                    };
                    if header.id != ids::CLUSTER || header.size.is_none() {
                        return Ok(false);
                    }
                    let end = header.end(segment_end);
                    let known = CuedCluster {
                        position: cluster,
                        data_start: header.data_start,
                        end,
                        timestamp: cluster_sizes::timestamp(&mut ebml, &header, end)?,
                    };
                    open = Some(known);
                    known
                }
            };
            let Some(child) =
                ebml.header_at(current.data_start.saturating_add(relative), current.end)?
            else {
                return Ok(false);
            };
            let block = match child.id {
                ids::SIMPLE_BLOCK => Some(Block::simple(ebml.data(&child, BLOCK_LIMIT)?)),
                ids::BLOCK_GROUP => Block::of_group(&mut ebml, &child, current.end)?,
                _ => return Ok(false),
            };
            if let Some(block) = block {
                block.packets(&mut self.tracks, current.timestamp, &mut queue)?;
            }
        }
        release_all(&mut self.tracks, &mut queue);
        self.queue = queue;
        self.cluster = None;
        self.position = segment_end;
        Ok(true)
    }

    /// The next frame in file order; `None` at the end of the segment.
    /// The frames of a laced block without a duration come once their
    /// track's next block is read, spread evenly up to it (`release`).
    ///
    /// # Errors
    /// Reading fails, a block is invalid, or a track's encoding is
    /// unsupported.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, ProbeError> {
        loop {
            if let Some(packet) = self.queue.pop() {
                return Ok(Some(packet));
            }
            if self.step()? {
                continue;
            }
            if !self.queue.is_holding() {
                return Ok(None);
            }
            // The end of the stream: no next block times the held ones.
            release_all(&mut self.tracks, &mut self.queue);
        }
    }

    /// Forgets the held blocks (their frames left the queue).
    fn forget_held(&mut self) {
        for track in &mut self.tracks {
            track.held = None;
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
                    block.packets(&mut self.tracks, cluster.timestamp, &mut self.queue)?;
                }
            }
            ids::BLOCK_GROUP => {
                if (!self.selective
                    || group_is_selected(&mut ebml, &self.tracks, &child, cluster.end)?)
                    && let Some(block) = Block::of_group(&mut ebml, &child, cluster.end)?
                {
                    block.packets(&mut self.tracks, cluster.timestamp, &mut self.queue)?;
                }
            }
            _ => {}
        }
        if self.queue.is_holding() && self.queue.bytes() > HOLD_LIMIT {
            release_all(&mut self.tracks, &mut self.queue);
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
        default_duration: track.default_duration,
        segment_time_scale: time_scale,
        time_scale: track_scale,
        codec_delay,
        subtitle: track.kind == TYPE_SUBTITLE,
        frame_length: FrameLength::of_codec(
            stream.info.codec_name.as_deref(),
            track.audio.sampling_frequency,
        ),
        held: None,
        previous: None,
    }
}

impl FrameLength {
    /// The frame length of the codec ffprobe names `codec`.
    fn of_codec(codec: Option<&str>, sampling_frequency: f64) -> Self {
        match codec {
            Some("aac") if (1.0..=1e7).contains(&sampling_frequency) => {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a rate in Hz, in range"
                )]
                let sample_rate = sampling_frequency.round() as u64;
                Self::Aac { sample_rate }
            }
            Some("mp1" | "mp2" | "mp3") => Self::MpegAudio,
            Some("ac3" | "eac3") => Self::Ac3,
            _ => Self::Unknown,
        }
    }

    /// The span of `frames` frames like `frame` (as the codec sees it), in
    /// segment timestamp units, as `DefaultDuration` is taken; `None` when
    /// the codec's frames have no fixed length or `frame` has no valid
    /// header.
    fn span(self, frame: &[u8], frames: i128, segment_time_scale: u64) -> Option<i128> {
        let samples = match self {
            Self::Aac { sample_rate } => FrameSamples {
                samples: 1024,
                sample_rate,
            },
            Self::MpegAudio => {
                let raw = u32::from_be_bytes(<[u8; 4]>::try_from(frame.get(..4)?).ok()?);
                let header = MpegAudioHeader::decode(raw)?;
                FrameSamples {
                    samples: u64::from(header.samples_per_frame()),
                    sample_rate: u64::from(header.sample_rate),
                }
            }
            Self::Ac3 => {
                let header = Ac3Frame::parse(frame)?;
                FrameSamples {
                    samples: u64::from(header.blocks) * 256,
                    sample_rate: u64::from(header.sample_rate),
                }
            }
            Self::Unknown => return None,
        };
        let per_second = i128::from(samples.sample_rate) * i128::from(segment_time_scale);
        (per_second > 0).then(|| frames * i128::from(samples.samples) * 1_000_000_000 / per_second)
    }
}

/// Times `held`'s frames and lets them (and the packets behind them) go:
/// spread evenly up to `next`, the time of the track's next block. Without
/// a later one (the end of the stream, a block without a time, or one not
/// after it), over the codec's frame length, else at the previous block's
/// per-frame duration; with none of these known only the first frame has
/// a time.
fn release(track: &mut TrackState, held: HeldBlock, next: Option<i64>, queue: &mut PacketQueue) {
    let gap = next
        .map(|next| i128::from(next) - i128::from(held.start))
        .filter(|gap| *gap > 0);
    let span = gap.or(held.codec_span).or_else(|| {
        track
            .previous
            .map(|previous| previous.span * held.frames / previous.frames)
    });
    if let Some(gap) = gap {
        track.previous = Some(LaceSpan {
            span: gap,
            frames: held.frames,
        });
    }
    let mut times = Vec::new();
    match span.filter(|span| *span > 0) {
        Some(span) => {
            for frame in 0..held.frames {
                let offset = span * frame / held.frames;
                let share = span * (frame + 1) / held.frames - offset;
                times.push(FrameTime {
                    pts: i64::try_from(i128::from(held.start) + offset).ok(),
                    duration: i64::try_from(share).ok().filter(|duration| *duration > 0),
                });
            }
        }
        None => times.push(FrameTime {
            pts: Some(held.start),
            duration: None,
        }),
    }
    queue.release(track.stream, &times);
}

/// Times every held block without a next one, and lets every held frame
/// go.
fn release_all(tracks: &mut [TrackState], queue: &mut PacketQueue) {
    for track in tracks {
        if let Some(held) = track.held.take() {
            release(track, held, None, queue);
        }
    }
    // No frame stays held without its block (which would end no read).
    queue.release_rest();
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

/// Whether the `Block` of the block group `group` (in a cluster ending at
/// `cluster_end`) is selected (a group without one is skipped).
fn group_is_selected<R: Read + Seek>(
    ebml: &mut EbmlReader<'_, R>,
    tracks: &[TrackState],
    group: &ElementHeader,
    cluster_end: u64,
) -> Result<bool, ProbeError> {
    for child in ebml.children(group, cluster_end)? {
        if child.id == ids::BLOCK {
            return is_selected(ebml, tracks, &child);
        }
    }
    Ok(false)
}

/// The segment's cue points, read from the file the first time.
fn loaded_cues<'cues, R: Read + Seek>(
    cues: &'cues mut Option<CuePoints>,
    reader: &mut R,
    file_size: u64,
    layout: &SegmentLayout,
) -> &'cues CuePoints {
    cues.get_or_insert_with(|| {
        let mut ebml = EbmlReader::new(reader, file_size);
        CuePoints::read(&mut ebml, layout).unwrap_or_default()
    })
}

impl WalkedClusters {
    /// Nothing walked yet; the walk starts at `first`.
    fn new(first: u64) -> Self {
        Self {
            clusters: Vec::new(),
            next: Some(first),
        }
    }

    /// The position of the last cluster before the first one timed after
    /// `time` (`first` when none comes before it). Clusters past the ones
    /// already known are stepped over only while none of those is timed
    /// after `time`.
    ///
    /// # Errors
    /// Reading fails.
    fn cluster_before<R: Read + Seek>(
        &mut self,
        ebml: &mut EbmlReader<'_, R>,
        first: u64,
        segment_end: u64,
        time: u64,
    ) -> Result<u64, ProbeError> {
        let mut after = self
            .clusters
            .iter()
            .position(|cluster| cluster.timestamp > time);
        while after.is_none()
            && let Some(position) = self.next
        {
            let known = self.clusters.len();
            self.step(ebml, position, segment_end)?;
            if self
                .clusters
                .get(known)
                .is_some_and(|cluster| cluster.timestamp > time)
            {
                after = Some(known);
            }
        }
        let before = match after {
            Some(index) => index.checked_sub(1),
            None => self.clusters.len().checked_sub(1),
        };
        Ok(before.map_or(first, |index| self.clusters[index].position))
    }

    /// Steps over the element at `position`, keeping it when it is a
    /// cluster with a timestamp.
    ///
    /// # Errors
    /// Reading fails.
    fn step<R: Read + Seek>(
        &mut self,
        ebml: &mut EbmlReader<'_, R>,
        position: u64,
        segment_end: u64,
    ) -> Result<(), ProbeError> {
        let Ok(Some(header)) = ebml.header_at(position, segment_end) else {
            self.next = None;
            return Ok(());
        };
        let Some(size) = header.size else {
            self.next = None;
            return Ok(());
        };
        let end = header.data_start.saturating_add(size);
        if header.id == ids::CLUSTER
            && let Some(timestamp) = cluster_sizes::timestamp(ebml, &header, end)?
        {
            self.clusters.push(WalkedCluster {
                position: header.position,
                timestamp,
            });
        }
        self.next = Some(end);
        Ok(())
    }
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

    /// The `Block` of a `BlockGroup` (in a cluster ending at
    /// `cluster_end`) with its references and duration.
    fn of_group<R: Read + Seek>(
        ebml: &mut EbmlReader<'_, R>,
        group: &ElementHeader,
        cluster_end: u64,
    ) -> Result<Option<Self>, ProbeError> {
        let mut block = None;
        let mut referenced = false;
        let mut duration = None;
        for child in ebml.children(group, cluster_end)? {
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
    /// tracks without a stream are dropped. It times the track's held
    /// block, and a laced block that no duration times is held in its
    /// turn (ffmpeg leaves its frames after the first without a time, for
    /// its parsers to fill).
    fn packets(
        self,
        tracks: &mut [TrackState],
        cluster_time: Option<u64>,
        queue: &mut PacketQueue,
    ) -> Result<(), ProbeError> {
        let invalid = || ProbeError::invalid(MATROSKA, "invalid block");
        let header = BlockHeader::parse(&self.data).ok_or_else(invalid)?;
        let Some(track) = tracks.iter_mut().find(|track| track.number == header.track) else {
            return Ok(());
        };
        let header_length = usize::try_from(header.length).map_err(|_| invalid())?;
        let flags = self.data[header_length - 1];
        let laces = Laces::parse(flags, &self.data[header_length..]).ok_or_else(invalid)?;
        let count = i128::try_from(laces.sizes.len()).map_err(|_| invalid())?;
        // ffmpeg: the default duration of all the laces together, in
        // segment units; each lace takes its share with the remainder
        // spread (`block_duration * (n + 1) / laces - block_duration * n
        // / laces`), so the laces add up to the block's span.
        let block_duration = match self.duration.filter(|duration| *duration != 0) {
            Some(duration) => i128::from(duration),
            None => {
                i128::from(track.default_duration) * count
                    / i128::from(track.segment_time_scale.max(1))
            }
        };
        // No time for a block that would start before 0 (ffmpeg's
        // `cluster_time >= -block_time`).
        let relative = i64::from(header.relative);
        let before_zero =
            cluster_time.is_some_and(|time| relative < 0 && time < relative.unsigned_abs());
        #[expect(clippy::cast_precision_loss, reason = "ffmpeg divides in doubles")]
        #[expect(clippy::cast_possible_truncation, reason = "ffmpeg truncates to int64")]
        let mut pts = cluster_time.filter(|_| !before_zero).map(|time| {
            // Saturating, as the casts do: the times are the file's.
            ((time as f64 / track.time_scale) as i64)
                .saturating_add(relative)
                .saturating_sub(track.codec_delay)
        });
        // The held block ends where this one starts.
        if let Some(held) = track.held.take() {
            release(track, held, pts, queue);
        }
        let hold = match pts.filter(|_| block_duration == 0 && count > 1) {
            Some(start) => {
                track.held = Some(HeldBlock {
                    start,
                    frames: count,
                    codec_span: None,
                });
                Hold::Held
            }
            None => {
                if block_duration > 0 {
                    track.previous = Some(LaceSpan {
                        span: block_duration,
                        frames: count,
                    });
                }
                Hold::Ready
            }
        };
        let keyframe = self.group_keyframe.unwrap_or(header.keyframe);
        let mut start = header_length + laces.header_length;
        let mut inflate_budget = content_encoding::INFLATED_LIMIT;
        for (lace, size) in (0_i128..).zip(laces.sizes) {
            let share = block_duration * (lace + 1) / count - block_duration * lace / count;
            let lace_duration = i64::try_from(share).unwrap_or(i64::MAX);
            let end = start.checked_add(size).ok_or_else(invalid)?;
            let frame = self.data.get(start..end).ok_or_else(invalid)?.to_vec();
            start = end;
            let data = track.encoding.decode(frame, &mut inflate_budget)?;
            if lace == 0
                && let Some(held) = track.held.as_mut()
            {
                held.codec_span = track
                    .frame_length
                    .span(&data, count, track.segment_time_scale);
            }
            queue.push(
                Packet {
                    stream_index: track.stream,
                    pts,
                    dts: None,
                    duration: Some(lace_duration).filter(|duration| *duration > 0),
                    keyframe,
                    data,
                },
                hold,
            );
            pts = pts
                .filter(|_| lace_duration > 0)
                .map(|time| time.saturating_add(lace_duration));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// An element with an 8-byte size.
    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        let size = u64::try_from(payload.len()).expect("small") | (1 << 56);
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    /// An unsigned element in 8 bytes.
    fn unsigned(id: &[u8], value: u64) -> Vec<u8> {
        element(id, &value.to_be_bytes())
    }

    /// A block's data: track 1 or 2 (one-byte numbers), its time, flags.
    fn block_data(track: u8, time: i16, flags: u8, frame: &[u8]) -> Vec<u8> {
        [
            &[0x80 | track],
            time.to_be_bytes().as_slice(),
            &[flags],
            frame,
        ]
        .concat()
    }

    /// Three clusters: big blocks of track 1 (no entry) around a
    /// `BlockGroup` of the subtitle track 2 each, cued block by block
    /// when `cued`.
    fn file(writing_app: &str, cued: bool) -> Vec<u8> {
        let ebml = element(
            &[0x1A, 0x45, 0xDF, 0xA3],
            &element(&[0x42, 0x82], b"matroska"),
        );
        let info = element(
            &[0x15, 0x49, 0xA9, 0x66],
            &[
                unsigned(&[0x2A, 0xD7, 0xB1], 1_000_000),
                element(&[0x57, 0x41], writing_app.as_bytes()),
            ]
            .concat(),
        );
        let entry = [
            unsigned(&[0xD7], 2),
            unsigned(&[0x73, 0xC5], 2),
            unsigned(&[0x83], 0x11),
            element(&[0x86], b"S_TEXT/UTF8"),
        ]
        .concat();
        let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &element(&[0xAE], &entry));
        let mut clusters = Vec::new();
        let mut targets = Vec::new();
        for index in 0..3_u64 {
            let mut payload = unsigned(&[0xE7], index * 1000);
            let mut relative = 0;
            for block in 0..4_i16 {
                let frame = block_data(1, block * 200, 0x80, &[0xAA; 3000]);
                payload.extend(element(&[0xA3], &frame));
                if block == 1 {
                    relative = payload.len();
                    let line = format!("line {index}");
                    let group = [
                        element(&[0xA1], &block_data(2, 100, 0, line.as_bytes())),
                        unsigned(&[0x9B], 500),
                    ]
                    .concat();
                    payload.extend(element(&[0xA0], &group));
                }
            }
            targets.push((index * 1000 + 100, clusters.len(), relative));
            clusters.extend(element(&[0x1F, 0x43, 0xB6, 0x75], &payload));
        }
        let cues = |base: usize| {
            let mut points = Vec::new();
            for (time, at, relative) in &targets {
                let positions = [
                    unsigned(&[0xF7], 2),
                    unsigned(&[0xF1], u64::try_from(base + at).expect("small")),
                    unsigned(&[0xF0], u64::try_from(*relative).expect("small")),
                ]
                .concat();
                let point = [unsigned(&[0xB3], *time), element(&[0xB7], &positions)].concat();
                points.extend(element(&[0xBB], &point));
            }
            element(&[0x1C, 0x53, 0xBB, 0x6B], &points)
        };
        let head = [info, tracks].concat();
        let cues = if cued {
            let size = cues(0).len();
            cues(head.len() + size)
        } else {
            Vec::new()
        };
        let segment = element(&[0x18, 0x53, 0x80, 0x67], &[head, cues, clusters].concat());
        [ebml, segment].concat()
    }

    fn demuxer(bytes: &[u8]) -> MatroskaDemuxer<Cursor<Vec<u8>>> {
        let size = u64::try_from(bytes.len()).expect("small");
        let mut demuxer = MatroskaDemuxer::open(Cursor::new(bytes.to_vec()), size).expect("opens");
        demuxer.select_streams(&[0]);
        demuxer
    }

    fn packets(demuxer: &mut MatroskaDemuxer<Cursor<Vec<u8>>>) -> Vec<Packet> {
        let mut found = Vec::new();
        while let Some(packet) = demuxer.next_packet().expect("reads") {
            found.push(packet);
        }
        found
    }

    #[test]
    fn subtitles_cued_by_mkvmerge_are_read_through_the_cues() {
        for app in ["mkvmerge v90.0 ('Hanging On') 64-bit", "no_variable_data"] {
            let bytes = file(app, true);
            let walked = packets(&mut demuxer(&bytes));
            let mut cued = demuxer(&bytes);
            assert!(cued.read_through_cues().expect("reads"), "{app}");
            let through_cues = packets(&mut cued);
            assert_eq!(walked.len(), 3);
            assert_eq!(walked[2].data, b"line 2");
            assert_eq!(walked[2].pts, Some(2100));
            assert_eq!(walked[2].duration, Some(500));
            assert_eq!(through_cues, walked);
        }
    }

    #[test]
    fn other_files_are_walked() {
        let cases = [
            (file("Lavf61.7.100", true), "another muxer"),
            (file("mkvmerge v90.0", false), "no cues"),
        ];
        for (bytes, case) in cases {
            let walked = packets(&mut demuxer(&bytes));
            let mut tried = demuxer(&bytes);
            assert!(!tried.read_through_cues().expect("reads"), "{case}");
            assert_eq!(packets(&mut tried), walked, "{case}");
            assert_eq!(walked.len(), 3, "{case}");
        }
        let bytes = file("mkvmerge v90.0", true);
        let size = u64::try_from(bytes.len()).expect("small");
        let mut everything = MatroskaDemuxer::open(Cursor::new(bytes), size).expect("opens");
        assert!(
            !everything.read_through_cues().expect("reads"),
            "nothing selected: every track is read"
        );
    }

    /// Track 1 with `default_duration` nanoseconds per frame, in
    /// millisecond units.
    fn track(default_duration: u64) -> TrackState {
        TrackState {
            number: 1,
            stream: 0,
            encoding: ContentEncoding::Plain,
            default_duration,
            segment_time_scale: 1_000_000,
            time_scale: 1.0,
            codec_delay: 0,
            subtitle: false,
            frame_length: FrameLength::Unknown,
            held: None,
            previous: None,
        }
    }

    /// The times of the frames of `blocks` (each in a cluster at its
    /// time), read in turn, to the end of the stream.
    fn block_times(
        blocks: &[(Vec<u8>, u64)],
        track: &TrackState,
    ) -> Vec<(Option<i64>, Option<i64>)> {
        let mut tracks = [track.clone()];
        let mut queue = PacketQueue::default();
        let mut found = Vec::new();
        for (data, cluster) in blocks {
            Block::simple(data.clone())
                .packets(&mut tracks, Some(*cluster), &mut queue)
                .expect("packets");
            while let Some(packet) = queue.pop() {
                found.push((packet.pts, packet.duration));
            }
        }
        release_all(&mut tracks, &mut queue);
        while let Some(packet) = queue.pop() {
            found.push((packet.pts, packet.duration));
        }
        found
    }

    fn times(data: Vec<u8>, cluster: u64, track: &TrackState) -> Vec<(Option<i64>, Option<i64>)> {
        block_times(&[(data, cluster)], track)
    }

    /// A fixed-laced block of track 1 at `time` in its cluster.
    fn fixed_laced(time: i16, frames: &[&[u8]]) -> Vec<u8> {
        let count = u8::try_from(frames.len() - 1).expect("few frames");
        block_data(
            1,
            time,
            0x84,
            &[&[count], frames.concat().as_slice()].concat(),
        )
    }

    fn timed(times: &[(i64, i64)]) -> Vec<(Option<i64>, Option<i64>)> {
        let mut found = Vec::new();
        for (pts, duration) in times {
            found.push((Some(*pts), Some(*duration)));
        }
        found
    }

    #[test]
    fn laces_without_a_duration_spread_to_the_next_block() {
        let frames: [&[u8]; 3] = [b"ab", b"cd", b"ef"];
        let blocks = [
            (fixed_laced(0, &frames), 1000),
            (fixed_laced(0, &frames[..2]), 1100),
            (fixed_laced(0, &frames[..2]), 1140),
        ];
        assert_eq!(
            block_times(&blocks, &track(0)),
            timed(&[
                (1000, 33),
                (1033, 33),
                (1066, 34),
                (1100, 20),
                (1120, 20),
                // The last block: the previous block's 20 ms a frame.
                (1140, 20),
                (1160, 20),
            ]),
            "each block spread over the gap to the next"
        );
        // Nothing to go by: only the first frame has a time, as ffmpeg
        // leaves it.
        assert_eq!(
            block_times(&[(fixed_laced(0, &frames[..2]), 1000)], &track(0)),
            [(Some(1000), None), (None, None)],
            "no next block, codec or previous block"
        );
    }

    #[test]
    fn the_last_laces_take_the_codec_frame_length() {
        // MPEG-1 layer 3 at 44.1 kHz: 1152 samples, 26.122 ms a frame.
        let mp3: &[u8] = &[0xFF, 0xFB, 0x90, 0x64];
        let mut mp3_track = track(0);
        mp3_track.frame_length = FrameLength::MpegAudio;
        assert_eq!(
            block_times(&[(fixed_laced(0, &[mp3, mp3, mp3]), 0)], &mp3_track),
            timed(&[(0, 26), (26, 26), (52, 26)]),
            "78 ms for three frames"
        );
        // AAC: 1024 samples at the track's 48 kHz, 21.333 ms a frame.
        let mut aac_track = track(0);
        aac_track.frame_length = FrameLength::of_codec(Some("aac"), 48_000.0);
        assert_eq!(
            block_times(&[(fixed_laced(0, &[b"a", b"b", b"c"]), 0)], &aac_track),
            timed(&[(0, 21), (21, 21), (42, 22)]),
            "64 ms for three frames"
        );
    }

    /// A file of an MP3 track 1 (no `DefaultDuration`) and a subtitle
    /// track 2: three laced MP3 frames at 0, a subtitle at 10, three more
    /// MP3 frames at 100.
    fn laced_mp3_file() -> Vec<u8> {
        let ebml = element(
            &[0x1A, 0x45, 0xDF, 0xA3],
            &element(&[0x42, 0x82], b"matroska"),
        );
        let info = element(
            &[0x15, 0x49, 0xA9, 0x66],
            &unsigned(&[0x2A, 0xD7, 0xB1], 1_000_000),
        );
        let entry = |number: u64, kind: u64, codec: &[u8]| {
            element(
                &[0xAE],
                &[
                    unsigned(&[0xD7], number),
                    unsigned(&[0x73, 0xC5], number),
                    unsigned(&[0x83], kind),
                    element(&[0x86], codec),
                ]
                .concat(),
            )
        };
        let tracks = element(
            &[0x16, 0x54, 0xAE, 0x6B],
            &[entry(1, 2, b"A_MPEG/L3"), entry(2, 0x11, b"S_TEXT/UTF8")].concat(),
        );
        let mp3: &[u8] = &[0xFF, 0xFB, 0x90, 0x64];
        let cluster = element(
            &[0x1F, 0x43, 0xB6, 0x75],
            &[
                unsigned(&[0xE7], 0),
                element(&[0xA3], &fixed_laced(0, &[mp3, mp3, mp3])),
                element(&[0xA3], &block_data(2, 10, 0x80, b"line")),
                element(&[0xA3], &fixed_laced(100, &[mp3, mp3, mp3])),
            ]
            .concat(),
        );
        let segment = element(&[0x18, 0x53, 0x80, 0x67], &[info, tracks, cluster].concat());
        [ebml, segment].concat()
    }

    #[test]
    fn held_laces_keep_the_file_order() {
        let bytes = laced_mp3_file();
        let size = u64::try_from(bytes.len()).expect("small");
        let mut demuxer = MatroskaDemuxer::open(Cursor::new(bytes), size).expect("opens");
        let mut found = Vec::new();
        for packet in packets(&mut demuxer) {
            found.push((packet.stream_index, packet.pts, packet.duration));
        }
        assert_eq!(
            found,
            [
                (0, Some(0), Some(33)),
                (0, Some(33), Some(33)),
                (0, Some(66), Some(34)),
                (1, Some(10), None),
                (0, Some(100), Some(26)),
                (0, Some(126), Some(26)),
                (0, Some(152), Some(26)),
            ],
            "the first MP3 block spread to the second, the second at the codec's frame length"
        );
    }

    #[test]
    fn laces_spread_the_default_duration_as_ffmpeg_does() {
        // Eight AAC frames of 21.333 ms (fixed lacing): 170 ms in all, not
        // 8 × 21.
        let mut data = vec![0x81, 0, 0, 0x84, 7];
        data.extend([0; 16]);
        let expected: Vec<(Option<i64>, Option<i64>)> = [
            (1000, 21),
            (1021, 21),
            (1042, 21),
            (1063, 22),
            (1085, 21),
            (1106, 21),
            (1127, 21),
            (1148, 22),
        ]
        .into_iter()
        .map(|(pts, duration)| (Some(pts), Some(duration)))
        .collect();
        assert_eq!(
            times(data, 1000, &track(21_333_333)),
            expected,
            "the laces add up to the block's span"
        );
    }

    #[test]
    fn blocks_before_zero_have_no_time() {
        let block = vec![0x81, 0xFF, 0xFE, 0x80, 0xAA];
        assert_eq!(
            times(block.clone(), 0, &track(0)),
            [(None, None)],
            "2 ms before a cluster at 0"
        );
        assert_eq!(
            times(block, 5, &track(0)),
            [(Some(3), None)],
            "2 ms before a cluster at 5"
        );
    }

    /// A file that counts the reads that reach it.
    #[derive(Debug)]
    struct CountedFile {
        inner: Cursor<Vec<u8>>,
        reads: usize,
    }

    impl Read for CountedFile {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            self.inner.read(buffer)
        }
    }

    impl Seek for CountedFile {
        fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(position)
        }
    }

    /// Where each cluster of `bytes` starts.
    fn cluster_positions(bytes: &[u8]) -> Vec<u64> {
        let mut found = Vec::new();
        for (at, window) in bytes.windows(4).enumerate() {
            if window == [0x1F, 0x43, 0xB6, 0x75] {
                found.push(u64::try_from(at).expect("small"));
            }
        }
        found
    }

    /// Seeks land on the cluster before the time, and a seek reads the
    /// file again only for what no earlier seek read: the Cues once, and
    /// without them each cluster header once.
    #[test]
    fn seeks_reuse_the_cues_and_the_clusters_walked() {
        for cued in [true, false] {
            let bytes = file("mkvmerge v90.0", cued);
            let clusters = cluster_positions(&bytes);
            assert_eq!(clusters.len(), 3, "cued: {cued}");
            let size = u64::try_from(bytes.len()).expect("small");
            let counted = CountedFile {
                inner: Cursor::new(bytes),
                reads: 0,
            };
            let mut demuxer = MatroskaDemuxer::open(counted, size).expect("opens");
            let mut seek = |time: u64| {
                demuxer.seek(0, time).expect("seeks");
                (demuxer.position, demuxer.reader.reads)
            };
            let (position, reads) = seek(2500);
            assert_eq!(position, clusters[2], "cued: {cued}");
            assert_eq!(seek(1500), (clusters[1], reads), "cued: {cued}");
            // With Cues too: before the first cue (100 ms), clusters are
            // walked.
            let (position, reads) = seek(50);
            assert_eq!(position, clusters[0], "cued: {cued}");
            assert_eq!(seek(50), (clusters[0], reads), "cued: {cued}");
            assert_eq!(seek(2500), (clusters[2], reads), "cued: {cued}");
            assert_eq!(seek(1999), (clusters[1], reads), "cued: {cued}");
            assert_eq!(seek(999), (clusters[0], reads), "cued: {cued}");
        }
    }
}
