//! `SegmentWindow`: which of a source's packets belong to one HLS segment,
//! and their decode times and durations as samples.

use foxden_probe::Packet;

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

/// A stream read alongside the tracks (a subtitle burnt in): every
/// packet of it read while the tracks' packets are, whatever its time.
#[derive(Debug)]
pub struct SideStream {
    pub stream: usize,
    pub packets: Vec<Packet>,
}

impl SideStream {
    #[must_use]
    pub fn new(stream: usize) -> Self {
        Self {
            stream,
            packets: Vec::new(),
        }
    }
}

/// A track's packets in a segment and the first one after it.
#[derive(Debug, Default)]
pub struct Collected {
    packets: Vec<Packet>,
    next: Option<Packet>,
    started: bool,
    /// Decode cuts: the video's ending keyframe was read.
    ending: Option<Ending>,
}

/// A decode cut's end: the keyframe at or after the segment's end, held
/// until the next packet shows whether pictures lead it.
#[derive(Debug)]
enum Ending {
    /// Nothing after it yet.
    Keyframe(Packet),
    /// Pictures shown inside the segment followed it (open GOP); it went
    /// into the segment as their reference.
    Leading,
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

/// Reads each track's packets in `window`, and the first one past it;
/// `side` gets its stream's packets read meanwhile.
pub fn collect(
    demuxer: &mut SourceDemuxer,
    tracks: &[RemuxTrack],
    window: SegmentWindow,
    cut: VideoCut,
    mut side: Option<&mut SideStream>,
) -> Result<Vec<Collected>, RemuxError> {
    let mut collected: Vec<Collected> = tracks.iter().map(|_| Collected::default()).collect();
    while let Some(packet) = demuxer.next_packet()? {
        if let Some(side) = side.as_deref_mut()
            && side.stream == packet.stream_index
        {
            side.packets.push(packet);
            continue;
        }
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
        let place = place(track, &mut slot.started, &packet, window);
        if cut == VideoCut::Decode && track.is_video() {
            let shown_inside = window
                .end
                .is_none_or(|end| track.ticks(packet.pts.unwrap_or(i64::MIN)) < end);
            place_decoded(slot, packet, place, shown_inside);
        } else {
            match place {
                Place::Before => {}
                Place::Inside => slot.packets.push(packet),
                Place::After => slot.next = Some(packet),
            }
        }
        if collected.iter().all(|slot| slot.next.is_some()) {
            break;
        }
    }
    for slot in &mut collected {
        if let Some(Ending::Keyframe(keyframe)) = slot.ending.take() {
            slot.next = Some(keyframe);
        }
    }
    Ok(collected)
}

/// Places a video packet of a decode cut. After the ending keyframe come
/// the pictures it leads (shown before it, decoded after it: open GOPs);
/// those shown inside the segment belong to it, and so does the keyframe
/// they reference. The first packet shown past the end ends the video.
fn place_decoded(slot: &mut Collected, packet: Packet, place: Place, shown_inside: bool) {
    match slot.ending.take() {
        None => match place {
            Place::Before => {}
            Place::Inside => slot.packets.push(packet),
            Place::After => slot.ending = Some(Ending::Keyframe(packet)),
        },
        Some(ending) if shown_inside => {
            if let Ending::Keyframe(keyframe) = ending {
                slot.packets.push(keyframe);
            }
            slot.packets.push(packet);
            slot.ending = Some(Ending::Leading);
        }
        Some(Ending::Keyframe(keyframe)) => slot.next = Some(keyframe),
        Some(Ending::Leading) => slot.next = Some(packet),
    }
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
