//! `RemuxSource`: a source file packaged as HLS fMP4 segments without
//! re-encoding: the init segment, and media segment `n` of a
//! `SegmentPlan` made on its own (each request reads only its part of the
//! file) yet lining up with its neighbours.

use std::path::Path;

use jf_probe::Packet;
use jf_probe::ProbeResult;
use jf_probe::Rational;

use crate::audio_sample_entry::AudioSampleEntry;
use crate::decode_times;
use crate::init_segment::Fmp4Track;
use crate::init_segment::InitSegment;
use crate::init_segment::TrackKind;
use crate::media_segment::Fmp4Sample;
use crate::media_segment::MediaSegment;
use crate::media_segment::TrackFragment;
use crate::remux_error::RemuxError;
use crate::segment_plan::SegmentPlan;
use crate::source_demuxer::SourceDemuxer;
use crate::track_timing::MEASURED_PACKETS;
use crate::track_timing::TrackTiming;
use crate::video_sample_entry::DolbyVisionSignal;
use crate::video_sample_entry::VideoSampleEntry;

/// Ticks (100 ns) per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// How far before a segment's start reading begins, so audio presenting
/// just after the cut is not missed.
const SEEK_MARGIN_TICKS: i64 = TICKS_PER_SECOND;
/// Packets read at most while measuring the tracks.
const MEASURE_LIMIT: usize = 20_000;

/// One packaged stream.
#[derive(Debug, Clone)]
pub struct RemuxTrack {
    /// The source stream's ffprobe index.
    pub stream: usize,
    pub track: Fmp4Track,
    pub time_base: Rational,
    pub timing: TrackTiming,
}

impl RemuxTrack {
    fn is_video(&self) -> bool {
        matches!(self.track.kind, TrackKind::Video { .. })
    }

    /// A time in the stream's time base as ticks, as keyframes are
    /// stored (truncated).
    fn ticks(&self, time: i64) -> i64 {
        let scaled =
            i128::from(time) * i128::from(self.time_base.num) * i128::from(TICKS_PER_SECOND)
                / i128::from(self.time_base.den);
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }

    /// Ticks in the stream's time base.
    fn time_of_ticks(&self, ticks: i64) -> i64 {
        let scaled = i128::from(ticks) * i128::from(self.time_base.den)
            / (i128::from(self.time_base.num) * i128::from(TICKS_PER_SECOND));
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }
}

/// A source file being packaged.
#[derive(Debug)]
pub struct RemuxSource {
    demuxer: SourceDemuxer,
    tracks: Vec<RemuxTrack>,
}

impl RemuxSource {
    /// Opens `path` to package `streams` (ffprobe indexes, video first)
    /// as tracks 1, 2, …, measuring their timing from the file's start.
    ///
    /// # Errors
    /// The file cannot be read, or a stream cannot be packaged natively.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        streams: &[usize],
        dolby_vision: DolbyVisionSignal,
    ) -> Result<Self, RemuxError> {
        if streams.is_empty() {
            return Err(RemuxError::NoStreams);
        }
        let mut demuxer = SourceDemuxer::open(path)?;
        let first = first_packets(&mut demuxer, streams)?;
        let mut tracks = Vec::with_capacity(streams.len());
        for (position, stream) in streams.iter().enumerate() {
            let track_id = u32::try_from(position + 1).unwrap_or(u32::MAX);
            let packets = &first[position];
            tracks.push(remux_track(
                &demuxer,
                probe,
                *stream,
                track_id,
                packets,
                dolby_vision,
            )?);
        }
        Ok(Self { demuxer, tracks })
    }

    /// The packaged tracks.
    #[must_use]
    pub fn tracks(&self) -> &[RemuxTrack] {
        &self.tracks
    }

    /// The init segment.
    #[must_use]
    pub fn init_segment(&self) -> Vec<u8> {
        InitSegment {
            tracks: self
                .tracks
                .iter()
                .map(|track| track.track.clone())
                .collect(),
        }
        .to_bytes()
    }

    /// Media segment `index` of `plan`: video from the first keyframe at or
    /// after the segment's start to the first one at or after its end,
    /// other tracks by presentation time.
    ///
    /// # Errors
    /// The segment is not in the plan, or reading fails.
    pub fn media_segment(
        &mut self,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<u8>, RemuxError> {
        let lengths = plan.lengths();
        let Some(length) = lengths.get(index) else {
            return Err(RemuxError::NoSegment(index));
        };
        let start: i64 = lengths[..index].iter().sum();
        let window = Window {
            start: (index > 0).then_some(start),
            end: (index + 1 < lengths.len()).then_some(start + length),
        };
        let lead = &self.tracks[0];
        let seek_to = window.start.map_or(0, |start| {
            lead.time_of_ticks(start - SEEK_MARGIN_TICKS).max(0)
        });
        self.demuxer.seek(lead.stream, seek_to)?;
        let collected = collect(&mut self.demuxer, &self.tracks, window)?;
        let mut fragments = Vec::new();
        for (track, packets) in self.tracks.iter().zip(collected) {
            if !packets.packets.is_empty() {
                fragments.push(fragment(track, packets));
            }
        }
        Ok(MediaSegment {
            sequence_number: u32::try_from(index + 1).unwrap_or(u32::MAX),
            fragments,
        }
        .to_bytes())
    }
}

/// A segment's bounds in ticks; `None` for the file's start or end.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: Option<i64>,
    end: Option<i64>,
}

/// A track's packets in a segment and the first one after it.
#[derive(Debug, Default)]
struct Collected {
    packets: Vec<Packet>,
    next: Option<Packet>,
    started: bool,
}

/// The first packets of each of `streams`, then back to the start.
fn first_packets(
    demuxer: &mut SourceDemuxer,
    streams: &[usize],
) -> Result<Vec<Vec<Packet>>, RemuxError> {
    let mut first = vec![Vec::new(); streams.len()];
    for _ in 0..MEASURE_LIMIT {
        let Some(packet) = demuxer.next_packet()? else {
            break;
        };
        if let Some(position) = streams
            .iter()
            .position(|stream| *stream == packet.stream_index)
            && first[position].len() < MEASURED_PACKETS
        {
            first[position].push(packet);
        }
        if first
            .iter()
            .all(|packets| packets.len() >= MEASURED_PACKETS)
        {
            break;
        }
    }
    demuxer.seek(streams[0], 0)?;
    Ok(first)
}

/// The track for one stream: its sample entry, kind and timing.
fn remux_track(
    demuxer: &SourceDemuxer,
    probe: &ProbeResult,
    stream: usize,
    track_id: u32,
    first: &[Packet],
    dolby_vision: DolbyVisionSignal,
) -> Result<RemuxTrack, RemuxError> {
    let info = probe.streams.get(stream).ok_or(RemuxError::NoStreams)?;
    let source = demuxer
        .streams()
        .iter()
        .find(|found| found.index == stream)
        .ok_or_else(|| RemuxError::UnsupportedCodec(info.codec_name.clone().unwrap_or_default()))?;
    let video = info.codec_type.as_deref() == Some("video");
    let kind = if video {
        TrackKind::Video {
            width: info.width.unwrap_or(0),
            height: info.height.unwrap_or(0),
        }
    } else {
        TrackKind::Audio
    };
    let private = &source.codec_private;
    let sample_entry = match (demuxer.is_matroska(), video) {
        (false, _) => private.clone(),
        (true, true) => VideoSampleEntry::from_matroska(info, private, dolby_vision)?.to_bytes(),
        (true, false) => {
            let first_data = first.first().map(|packet| packet.data.as_slice());
            AudioSampleEntry::from_matroska(info, private, first_data, track_id)?.to_bytes()
        }
    };
    let time_base = source.time_base;
    if time_base.num != 1 || time_base.den <= 0 {
        return Err(RemuxError::UnsupportedValue {
            codec: info.codec_name.clone().unwrap_or_default(),
            field: "time base",
            value: time_base.to_string(),
        });
    }
    let timing = TrackTiming::measure(first, demuxer.is_matroska() && video);
    Ok(RemuxTrack {
        stream,
        track: Fmp4Track {
            track_id,
            kind,
            timescale: u32::try_from(time_base.den).unwrap_or(u32::MAX),
            sample_entry,
            edit_media_time: u32::try_from(timing.shift).ok().filter(|shift| *shift > 0),
            language: info.tags.get("language").cloned(),
        },
        time_base,
        timing,
    })
}

/// Reads each track's packets in `window`, and the first one past it.
fn collect(
    demuxer: &mut SourceDemuxer,
    tracks: &[RemuxTrack],
    window: Window,
) -> Result<Vec<Collected>, RemuxError> {
    let mut collected: Vec<Collected> = tracks.iter().map(|_| Collected::default()).collect();
    while let Some(packet) = demuxer.next_packet()? {
        let Some(position) = tracks
            .iter()
            .position(|track| track.stream == packet.stream_index)
        else {
            continue;
        };
        let track = &tracks[position];
        let slot = &mut collected[position];
        if slot.next.is_some() {
            continue;
        }
        match place(track, &mut slot.started, &packet, window) {
            Place::Before => {}
            Place::Inside => slot.packets.push(packet),
            Place::After => slot.next = Some(packet),
        }
        if collected.iter().all(|slot| slot.next.is_some()) {
            break;
        }
    }
    Ok(collected)
}

/// Where a packet falls relative to a segment.
enum Place {
    Before,
    Inside,
    After,
}

/// Where `packet` of `track` falls: video starts at the first keyframe at
/// or after the start (`started` records it) and ends at the first
/// keyframe at or after the end; other tracks go by presentation time.
fn place(track: &RemuxTrack, started: &mut bool, packet: &Packet, window: Window) -> Place {
    let ticks = track.ticks(packet.pts.unwrap_or(i64::MIN));
    let after_start = window.start.is_none_or(|start| ticks >= start);
    let past_end = window.end.is_some_and(|end| ticks >= end);
    if !track.is_video() {
        return match (after_start, past_end) {
            (_, true) => Place::After,
            (true, false) => Place::Inside,
            (false, false) => Place::Before,
        };
    }
    if !*started {
        if window.start.is_some() && !(packet.keyframe && after_start) {
            return Place::Before;
        }
        if packet.keyframe && past_end {
            // No keyframe inside this segment: its video is empty.
            return Place::After;
        }
        *started = true;
        return Place::Inside;
    }
    if packet.keyframe && past_end {
        Place::After
    } else {
        Place::Inside
    }
}

/// A track's samples: decode times (stored, or guessed for Matroska
/// video), durations as the steps between them, shifted by the track's
/// constant shift.
fn fragment(track: &RemuxTrack, collected: Collected) -> TrackFragment {
    let Collected { packets, next, .. } = collected;
    let timing = &track.timing;
    let mut pts: Vec<i64> = packets
        .iter()
        .map(|packet| packet.pts.unwrap_or(0))
        .collect();
    if let Some(next) = &next {
        pts.push(next.pts.unwrap_or(0));
    }
    let decode: Vec<i64> = if timing.guess_decode_times {
        decode_times::decode_times(&pts, timing.reorder_depth, timing.frame_duration)
    } else {
        let mut stored: Vec<i64> = packets
            .iter()
            .map(|packet| packet.dts.or(packet.pts).unwrap_or(0))
            .collect();
        if let Some(next) = &next {
            stored.push(next.dts.or(next.pts).unwrap_or(0));
        }
        stored
    };
    let mut samples = Vec::with_capacity(packets.len());
    for (index, packet) in packets.into_iter().enumerate() {
        let duration = match decode.get(index + 1) {
            Some(next_decode) => next_decode - decode[index],
            None => packet.duration.unwrap_or(timing.frame_duration),
        };
        samples.push(Fmp4Sample {
            duration: u32::try_from(duration.max(0)).unwrap_or(0),
            composition_offset: i32::try_from(pts[index] - decode[index]).unwrap_or(0),
            keyframe: packet.keyframe,
            data: packet.data,
        });
    }
    TrackFragment {
        track_id: track.track.track_id,
        base_decode_time: u64::try_from(decode.first().copied().unwrap_or(0) + timing.shift)
            .unwrap_or(0),
        samples,
    }
}
