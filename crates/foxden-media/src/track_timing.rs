//! `TrackTiming`: how a track's times map into fMP4, measured once from
//! the start of the file so that every segment request agrees.

use foxden_probe::Packet;

use crate::decode_times;

/// Packets of a track measured.
pub const MEASURED_PACKETS: usize = 64;

/// A track's time mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackTiming {
    /// Added to every time so no decode time is negative (the init
    /// segment's edit takes it off again).
    pub shift: i64,
    /// How far frames are reordered, for decode times guessed from
    /// presentation times (Matroska video); 0 otherwise.
    pub reorder_depth: usize,
    /// The shortest step between presentation times (for decode times
    /// before the first frame and a last sample without a duration).
    pub frame_duration: i64,
    /// Decode times are guessed from presentation times.
    pub guess_decode_times: bool,
}

impl TrackTiming {
    /// The timing of a track from its first packets (in decode order).
    #[must_use]
    pub fn measure(first_packets: &[Packet], guess_decode_times: bool) -> Self {
        let mut pts: Vec<i64> = first_packets
            .iter()
            .filter_map(|packet| packet.pts)
            .collect();
        let reorder_depth = if guess_decode_times {
            decode_times::reorder_depth(&pts)
        } else {
            0
        };
        pts.sort_unstable();
        let frame_duration = pts
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .filter(|step| *step > 0)
            .min()
            .unwrap_or(1);
        let first_decode = if guess_decode_times {
            pts.first().copied().unwrap_or(0)
                - i64::try_from(reorder_depth).unwrap_or(0) * frame_duration
        } else {
            first_packets
                .iter()
                .filter_map(|packet| packet.dts.or(packet.pts))
                .min()
                .unwrap_or(0)
        };
        Self {
            shift: (-first_decode).max(0),
            reorder_depth,
            frame_duration,
            guess_decode_times,
        }
    }
}

#[cfg(test)]
mod tests {
    use foxden_probe::Packet;

    use super::TrackTiming;

    fn packet(pts: i64, dts: Option<i64>) -> Packet {
        Packet {
            stream_index: 0,
            pts: Some(pts),
            dts,
            duration: None,
            keyframe: false,
            data: Vec::new(),
        }
    }

    #[test]
    fn guessed_decode_times_start_before_the_first_frame() {
        let packets: Vec<Packet> = [0, 167, 83, 42, 125]
            .iter()
            .map(|pts| packet(*pts, None))
            .collect();
        let timing = TrackTiming::measure(&packets, true);
        assert_eq!((timing.reorder_depth, timing.frame_duration), (2, 41));
        assert_eq!(timing.shift, 82, "two frames before 0");
    }

    #[test]
    fn stored_decode_times_and_priming() {
        let packets = [packet(-1024, Some(-1024)), packet(0, Some(0))];
        let timing = TrackTiming::measure(&packets, false);
        assert_eq!((timing.shift, timing.reorder_depth), (1024, 0));
    }
}
