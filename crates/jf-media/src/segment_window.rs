//! `SegmentWindow`: which of a source's packets belong to one HLS segment,
//! and their decode times and durations as samples.

use jf_probe::Packet;

use crate::decode_times;
use crate::remux_error::RemuxError;
use crate::remux_track::RemuxTrack;
use crate::segment_plan::SegmentPlan;
use crate::source_demuxer::SourceDemuxer;

/// A segment's bounds in ticks; `None` for the file's start or end.
#[derive(Debug, Clone, Copy)]
pub struct SegmentWindow {
    pub start: Option<i64>,
    pub end: Option<i64>,
}

impl SegmentWindow {
    /// Segment `index` of `plan`.
    pub fn of(plan: &SegmentPlan, index: usize) -> Result<Self, RemuxError> {
        let lengths = plan.lengths();
        let Some(length) = lengths.get(index) else {
            return Err(RemuxError::NoSegment(index));
        };
        let start: i64 = lengths[..index].iter().sum();
        Ok(Self {
            start: (index > 0).then_some(start),
            end: (index + 1 < lengths.len()).then_some(start + length),
        })
    }
}

/// A track's packets in a segment and the first one after it.
#[derive(Debug, Default)]
pub struct Collected {
    packets: Vec<Packet>,
    next: Option<Packet>,
    started: bool,
}

impl Collected {
    /// The packets inside the segment.
    #[must_use]
    pub fn packets(&self) -> &[Packet] {
        &self.packets
    }
}

/// Where a segment's video starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCut {
    /// At the first keyframe at or after the start (copied video).
    Keyframe,
    /// Wherever reading starts: everything a decoder needs to reach the
    /// start (re-encoded video, cut after decoding).
    Decode,
}

/// Reads each track's packets in `window`, and the first one past it.
pub fn collect(
    demuxer: &mut SourceDemuxer,
    tracks: &[RemuxTrack],
    window: SegmentWindow,
    cut: VideoCut,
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
        if cut == VideoCut::Decode && track.is_video() && packet.keyframe {
            // Decoding starts at the first keyframe read, before the
            // segment's start.
            slot.started = true;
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
fn place(track: &RemuxTrack, started: &mut bool, packet: &Packet, window: SegmentWindow) -> Place {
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

/// A sample with its times in the stream's time base (not shifted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedSample {
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// A track's samples: decode times (stored, or guessed for Matroska
/// video) and durations as the steps between them.
pub fn timed_samples(track: &RemuxTrack, collected: Collected) -> Vec<TimedSample> {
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
        samples.push(TimedSample {
            pts: pts[index],
            dts: decode[index],
            duration,
            keyframe: packet.keyframe,
            data: packet.data,
        });
    }
    samples
}
