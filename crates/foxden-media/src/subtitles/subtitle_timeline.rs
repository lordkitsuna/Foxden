//! `SubtitleTimeline`: a picture subtitle track's pictures with the times
//! ffmpeg's CLI shows them over the video (`sub2video`, ADR 0057).

use foxden_probe::Packet;
use foxden_probe::Rational;

use crate::subtitles::pgs_decoder::PgsDecoder;
use crate::subtitles::subtitle_picture::SubtitlePicture;
use crate::subtitles::vobsub_decoder::VobSubDecoder;

/// ffmpeg's `AV_TIME_BASE`: times here are microseconds.
const MICROSECONDS_PER_SECOND: i64 = 1_000_000;

/// How long pictures stay after the earliest time asked for, so that a
/// segment asked for again (a retry, a short seek back) finds them.
const RETENTION_MICROSECONDS: i64 = 120 * MICROSECONDS_PER_SECOND;

/// A picture subtitle codec decoded natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureSubtitleCodec {
    Pgs,
    VobSub,
}

impl PictureSubtitleCodec {
    /// The codec of an ffprobe codec name (`hdmv_pgs_subtitle`,
    /// `dvd_subtitle`, and the short names ffmpeg's decoders go by).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "hdmv_pgs_subtitle" | "pgssub" => Some(Self::Pgs),
            "dvd_subtitle" | "dvdsub" => Some(Self::VobSub),
            _ => None,
        }
    }
}

#[derive(Debug)]
enum Decoder {
    Pgs(PgsDecoder),
    VobSub(VobSubDecoder),
}

/// A picture with the times it shows, in microseconds: from `start`
/// until the next picture or until a video frame comes at `end` or
/// later (`i64::MAX`: no end).
#[derive(Debug)]
struct TimedPicture {
    start: i64,
    end: i64,
    picture: SubtitlePicture,
}

/// A packet fed, told apart by its time and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FedPacket {
    pts: i64,
    data: Vec<u8>,
}

/// The pictures of one subtitle track decoded so far, packets fed in
/// file order.
#[derive(Debug)]
pub struct SubtitleTimeline {
    codec: PictureSubtitleCodec,
    private: Vec<u8>,
    time_base: Rational,
    decoder: Decoder,
    /// The last packet fed: reads overlap, and the next one's packets
    /// are fed from after it.
    last_fed: Option<FedPacket>,
    /// Times before this were dropped (or never fed).
    covered_from: i64,
    /// In feeding order; each picture's number is `first_number` plus its
    /// position.
    pictures: Vec<TimedPicture>,
    first_number: u64,
}

impl SubtitleTimeline {
    /// A timeline for a track of `codec` with the container's codec
    /// private data and time base; `None` when the private data does not
    /// describe a VobSub track.
    #[must_use]
    pub fn new(codec: PictureSubtitleCodec, private: &[u8], time_base: Rational) -> Option<Self> {
        Some(Self {
            codec,
            private: private.to_vec(),
            time_base,
            decoder: new_decoder(codec, private)?,
            last_fed: None,
            covered_from: i64::MIN,
            pictures: Vec::new(),
            first_number: 0,
        })
    }

    /// Feeds the track's `packets` read for video from `from`
    /// (microseconds) on, in file order. Packets already fed are skipped;
    /// asking for a time before what the timeline still holds starts it
    /// again there, as ffmpeg's CLI starts again after a seek.
    ///
    /// Packets need not come in time order: a PGS display set stored a
    /// segment per block (Matroska files ffmpeg muxed before its
    /// `pgs_frame_merge`) has every segment at its presentation's time
    /// or before it, so what was fed is found by the last packet, not
    /// by a time.
    pub fn feed(&mut self, from: i64, packets: &[Packet]) {
        if from < self.covered_from {
            self.restart(from);
        }
        let mut last = None;
        for packet in &packets[self.fresh_from(packets)..] {
            let Some(pts) = packet.pts else {
                continue;
            };
            self.decode(packet);
            last = Some((pts, packet));
        }
        if let Some((pts, packet)) = last {
            self.last_fed = Some(FedPacket {
                pts,
                data: packet.data.clone(),
            });
        }
        self.forget_before(from.saturating_sub(RETENTION_MICROSECONDS));
    }

    /// Where the packets not fed yet start in `packets`: after the last
    /// packet fed when they hold it (overlapping reads), else at the
    /// first one later than it.
    fn fresh_from(&self, packets: &[Packet]) -> usize {
        let Some(last) = &self.last_fed else {
            return 0;
        };
        if let Some(position) = packets
            .iter()
            .rposition(|packet| packet.pts == Some(last.pts) && packet.data == last.data)
        {
            return position + 1;
        }
        packets
            .iter()
            .position(|packet| packet.pts.is_some_and(|pts| pts > last.pts))
            .unwrap_or(packets.len())
    }

    /// The picture showing over a video frame at `time` (microseconds)
    /// and its number (it changes when the picture does), as `sub2video`
    /// shows it: the last to start at or before `time`, unless its end
    /// has come (a frame 1 µs past it clears it: ffmpeg compares the
    /// frame's time less 1) or it is empty.
    #[must_use]
    pub fn showing(&self, time: i64) -> Option<(u64, &SubtitlePicture)> {
        let position = self
            .pictures
            .iter()
            .rposition(|timed| timed.start <= time)?;
        let timed = &self.pictures[position];
        if time > timed.end || timed.picture.bitmaps.is_empty() {
            return None;
        }
        let number = self.first_number + u64::try_from(position).unwrap_or(u64::MAX);
        Some((number, &timed.picture))
    }

    fn restart(&mut self, from: i64) {
        self.decoder =
            new_decoder(self.codec, &self.private).expect("the private data was accepted before");
        self.last_fed = None;
        self.first_number += u64::try_from(self.pictures.len()).unwrap_or(u64::MAX);
        self.pictures.clear();
        self.covered_from = from;
    }

    fn decode(&mut self, packet: &Packet) {
        let picture = match &mut self.decoder {
            Decoder::Pgs(decoder) => decoder.decode(&packet.data, packet.pts),
            Decoder::VobSub(decoder) => decoder.decode(&packet.data, packet.pts),
        };
        if let Some(picture) = picture {
            self.add(picture, packet);
        }
    }

    /// Times `picture`, decoded from `packet`.
    fn add(&mut self, mut picture: SubtitlePicture, packet: &Packet) {
        // ffmpeg's decode.c: a 0 end of a picture with bitmaps becomes
        // the packet's duration.
        if picture.end_ms == 0
            && !picture.bitmaps.is_empty()
            && let Some(duration) = packet.duration
        {
            let milliseconds =
                foxden_probe::rescale(duration, self.time_base.num * 1000, self.time_base.den);
            picture.end_ms = u32::try_from(milliseconds.max(0)).unwrap_or(u32::MAX);
        }
        let pts = self.microseconds(picture.pts.or(packet.pts).unwrap_or(0));
        let end = if picture.end_ms == u32::MAX {
            i64::MAX
        } else {
            pts + i64::from(picture.end_ms) * 1000
        };
        self.pictures.push(TimedPicture {
            start: pts + i64::from(picture.start_ms) * 1000,
            end,
            picture,
        });
    }

    /// Drops the pictures replaced before `time`, keeping the one showing
    /// then.
    fn forget_before(&mut self, time: i64) {
        let Some(showing) = self.pictures.iter().rposition(|timed| timed.start <= time) else {
            return;
        };
        if showing > 0 {
            self.pictures.drain(..showing);
            self.first_number += u64::try_from(showing).unwrap_or(u64::MAX);
            self.covered_from = self.covered_from.max(time);
        }
    }

    /// A time in the track's time base as microseconds (`av_rescale_q`).
    fn microseconds(&self, time: i64) -> i64 {
        foxden_probe::rescale(
            time,
            self.time_base.num * MICROSECONDS_PER_SECOND,
            self.time_base.den,
        )
    }
}

fn new_decoder(codec: PictureSubtitleCodec, private: &[u8]) -> Option<Decoder> {
    Some(match codec {
        PictureSubtitleCodec::Pgs => Decoder::Pgs(PgsDecoder::new()),
        PictureSubtitleCodec::VobSub => Decoder::VobSub(VobSubDecoder::new(private)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitles::subtitle_picture::SubtitleBitmap;

    const PRIVATE: &[u8] = b"size: 64x36\n";

    /// A timeline in milliseconds.
    fn timeline() -> SubtitleTimeline {
        let time_base = Rational { num: 1, den: 1000 };
        SubtitleTimeline::new(PictureSubtitleCodec::VobSub, PRIVATE, time_base).expect("timeline")
    }

    fn packet(pts: i64, duration: Option<i64>) -> Packet {
        Packet {
            stream_index: 1,
            pts: Some(pts),
            dts: None,
            duration,
            keyframe: true,
            data: Vec::new(),
        }
    }

    /// A picture at `pts` ms shown from `start_ms` to `end_ms` after it,
    /// with one bitmap unless `empty`.
    fn picture(pts: i64, start_ms: u32, end_ms: u32, empty: bool) -> SubtitlePicture {
        let bitmap = SubtitleBitmap {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            rgba: vec![255; 4],
            forced: false,
        };
        SubtitlePicture {
            pts: Some(pts),
            start_ms,
            end_ms,
            canvas_width: 64,
            canvas_height: 36,
            bitmaps: if empty { Vec::new() } else { vec![bitmap] },
        }
    }

    fn shown(timeline: &SubtitleTimeline, milliseconds: i64) -> Option<u64> {
        timeline
            .showing(milliseconds * 1000)
            .map(|(number, _)| number)
    }

    #[test]
    fn pictures_show_from_their_start_until_their_end_or_the_next() {
        let mut timeline = timeline();
        // At 1 s from 100 ms on, until 2 s after its time.
        timeline.add(picture(1000, 100, 2000, false), &packet(1000, None));
        // At 5 s with no end; cleared at 8 s by an empty picture.
        timeline.add(picture(5000, 0, u32::MAX, false), &packet(5000, None));
        timeline.add(picture(8000, 0, u32::MAX, true), &packet(8000, None));
        assert_eq!(shown(&timeline, 1099), None, "before its start");
        assert_eq!(shown(&timeline, 1100), Some(0));
        // The end is acted on 1 µs late, as ffmpeg's heartbeat does.
        assert_eq!(
            timeline.showing(3_000_000).map(|(number, _)| number),
            Some(0)
        );
        assert_eq!(timeline.showing(3_000_001), None, "past its end");
        assert_eq!(shown(&timeline, 5000), Some(1));
        assert_eq!(shown(&timeline, 7999), Some(1), "no end: until the next");
        assert_eq!(shown(&timeline, 8000), None, "an empty picture clears");
    }

    #[test]
    fn a_zero_end_becomes_the_packet_duration() {
        let mut timeline = timeline();
        timeline.add(picture(1000, 0, 0, false), &packet(1000, Some(500)));
        assert_eq!(shown(&timeline, 1500), Some(0));
        assert_eq!(shown(&timeline, 1501), None);
    }

    #[test]
    fn packets_are_fed_once_and_old_pictures_dropped() {
        let mut timeline = timeline();
        let packets = [packet(1000, None), packet(2000, None)];
        let fed = |timeline: &SubtitleTimeline| timeline.last_fed.as_ref().map(|fed| fed.pts);
        timeline.feed(0, &packets);
        assert_eq!(fed(&timeline), Some(2000));
        for (position, pts) in [1000, 200_000, 400_000].into_iter().enumerate() {
            timeline.add(picture(pts, 0, u32::MAX, false), &packet(pts, None));
            assert_eq!(timeline.pictures.len(), position + 1);
        }
        // Asking for 400 s keeps what shows from two minutes before on.
        timeline.feed(400_000_000, &packets);
        assert_eq!(fed(&timeline), Some(2000), "nothing fed again");
        assert_eq!(timeline.pictures.len(), 2, "the first was replaced");
        assert_eq!(shown(&timeline, 300_000), Some(1), "numbers stay");
        // Asking for a time before what is kept starts again.
        timeline.feed(0, &[]);
        assert!(timeline.pictures.is_empty());
        assert_eq!(fed(&timeline), None);
    }

    /// A PGS segment.
    fn segment(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![kind];
        data.extend_from_slice(&u16::try_from(payload.len()).expect("short").to_be_bytes());
        data.extend_from_slice(payload);
        data
    }

    #[test]
    fn a_display_set_stored_a_segment_per_packet_is_shown() {
        let time_base = Rational { num: 1, den: 1000 };
        let mut timeline =
            SubtitleTimeline::new(PictureSubtitleCodec::Pgs, &[], time_base).expect("timeline");
        // A 64x36 epoch showing a 4x2 object at (8, 8), every segment at
        // the presentation's time.
        let rle = [1, 1, 2, 2, 0, 0, 2, 2, 1, 1, 0, 0];
        let mut object = vec![0, 0, 0, 0xC0, 0, 0, 16, 0, 4, 0, 2];
        object.extend_from_slice(&rle);
        let segments = [
            segment(
                0x16,
                &[
                    0, 64, 0, 36, 0x10, 0, 1, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 8, 0, 8,
                ],
            ),
            segment(0x14, &[0, 0, 1, 235, 128, 128, 255, 2, 16, 128, 128, 255]),
            segment(0x15, &object),
            segment(0x80, &[]),
        ];
        let packets: Vec<Packet> = segments
            .into_iter()
            .map(|data| Packet {
                data,
                ..packet(1000, None)
            })
            .collect();
        timeline.feed(0, &packets);
        let (_, picture) = timeline.showing(1_000_000).expect("the display set shows");
        assert_eq!(picture.bitmaps.len(), 1);
        timeline.feed(0, &packets);
        assert_eq!(
            timeline.pictures.len(),
            1,
            "an overlapping read is not fed again"
        );
    }
}
