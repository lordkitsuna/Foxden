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

/// A decode cut's end: the keyframe at or after the segment's end and
/// the pictures it leads (open GOPs: after it in decode order, shown
/// before it), held until a packet shown after it (or the next keyframe)
/// shows whether any of them is shown inside the segment.
#[derive(Debug)]
struct Ending {
    keyframe: Packet,
    /// Every leading picture so far, in decode order: those shown inside
    /// the segment may reference the others (hierarchical B pictures).
    leading: Vec<Packet>,
    /// One of `leading` is shown inside the segment: the keyframe and all
    /// of them go into it, to be decoded.
    needed: bool,
}

/// Leading pictures held at most: a keyframe leads no more pictures than
/// a decoder may reorder (16 in H.264 and HEVC); past that the times
/// cannot be a GOP's, and the segment ends.
const MAX_LEADING_PICTURES: usize = 32;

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
        end_decoded(slot, None);
    }
    Ok(collected)
}

/// Places a video packet of a decode cut. After the ending keyframe come
/// the pictures it leads (shown before it, decoded after it: open GOPs);
/// when any of them is shown inside the segment, it belongs to it, and so
/// do the keyframe and the other leading pictures, which it may reference
/// (a hierarchical B picture shown inside can follow one shown past the
/// end in decode order). The first packet shown after the keyframe, or
/// the next keyframe, ends the video.
fn place_decoded(slot: &mut Collected, packet: Packet, place: Place, shown_inside: bool) {
    let Some(mut ending) = slot.ending.take() else {
        match place {
            Place::Before => {}
            Place::Inside => slot.packets.push(packet),
            Place::After => {
                slot.ending = Some(Ending {
                    keyframe: packet,
                    leading: Vec::new(),
                    needed: false,
                });
            }
        }
        return;
    };
    let leads = !packet.keyframe
        && ending.leading.len() < MAX_LEADING_PICTURES
        && packet
            .pts
            .zip(ending.keyframe.pts)
            .is_some_and(|(pts, keyframe)| pts < keyframe);
    if leads {
        ending.needed |= shown_inside;
        ending.leading.push(packet);
        slot.ending = Some(ending);
    } else {
        slot.ending = Some(ending);
        end_decoded(slot, Some(packet));
    }
}

/// Ends a decode cut's video at `after` (the first packet past it; `None`
/// at the end of the file): the ending keyframe and its leading pictures
/// join the segment when one of them is shown inside it, else the
/// keyframe is the packet after it.
fn end_decoded(slot: &mut Collected, after: Option<Packet>) {
    let Some(Ending {
        keyframe,
        leading,
        needed,
    }) = slot.ending.take()
    else {
        return;
    };
    if needed {
        slot.packets.push(keyframe);
        slot.packets.extend(leading);
        slot.next = after;
    } else {
        slot.next = Some(keyframe);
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

#[cfg(test)]
mod tests {
    use foxden_probe::Packet;

    use super::Collected;
    use super::Place;

    /// A video packet shown at `pts`.
    fn packet(pts: i64, keyframe: bool) -> Packet {
        Packet {
            stream_index: 0,
            pts: Some(pts),
            dts: None,
            duration: None,
            keyframe,
            data: Vec::new(),
        }
    }

    /// `packets` (decode order) placed as `collect` places a decode cut's
    /// video once decoding has started, the segment ending at `end`.
    fn decode_cut(packets: &[(i64, bool)], end: i64) -> Collected {
        let mut slot = Collected::default();
        for &(pts, keyframe) in packets {
            if slot.next.is_some() {
                continue;
            }
            let place = if keyframe && pts >= end {
                Place::After
            } else {
                Place::Inside
            };
            super::place_decoded(&mut slot, packet(pts, keyframe), place, pts < end);
        }
        super::end_decoded(&mut slot, None);
        slot
    }

    fn shown(slot: &Collected) -> Vec<i64> {
        slot.packets
            .iter()
            .map(|packet| packet.pts.expect("timed"))
            .collect()
    }

    #[test]
    fn a_decode_cut_keeps_leading_pictures_shown_inside() {
        // An open GOP's keyframe at 80 leads hierarchical B pictures
        // (60, then 50 and 70 referencing it); the segment ends at 55, so
        // 50 is shown inside although 60 comes first and is not.
        let packets = [
            (0, true),
            (40, false),
            (20, false),
            (80, true),
            (60, false),
            (50, false),
            (70, false),
            (120, false),
        ];
        let slot = decode_cut(&packets, 55);
        assert_eq!(
            shown(&slot),
            [0, 40, 20, 80, 60, 50, 70],
            "the keyframe and every picture it leads, for 50"
        );
        assert_eq!(slot.next.and_then(|next| next.pts), Some(120));
    }

    #[test]
    fn a_decode_cut_without_leading_pictures_inside_stops_at_the_keyframe() {
        let packets = [(0, true), (40, false), (20, false), (80, true), (60, false)];
        let slot = decode_cut(&packets, 50);
        assert_eq!(shown(&slot), [0, 40, 20]);
        assert_eq!(
            slot.next.and_then(|next| next.pts),
            Some(80),
            "the keyframe is the next segment's"
        );
        // Closed GOP: the keyframe is followed by pictures shown after it.
        let closed = decode_cut(&[(0, true), (40, false), (80, true), (120, false)], 50);
        assert_eq!(shown(&closed), [0, 40]);
        assert_eq!(closed.next.and_then(|next| next.pts), Some(80));
    }

    #[test]
    fn a_decode_cut_ending_with_the_file_keeps_leading_pictures() {
        let slot = decode_cut(&[(0, true), (80, true), (40, false)], 50);
        assert_eq!(shown(&slot), [0, 80, 40]);
        assert!(slot.next.is_none(), "nothing after the file");
    }
}
