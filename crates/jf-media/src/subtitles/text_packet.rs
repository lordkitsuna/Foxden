//! `TextPacket`: a text subtitle demuxer's packet, and the queue's
//! finishing (libavformat `ff_subtitles_queue_finalize`): sorted by time
//! then file position, a negative duration replaced by the time to the
//! next packet, and repeats of the packet before dropped.

/// The text rectangle a SubRip timing line gives (`X1:… X2:… Y1:… Y2:…`,
/// -1 for coordinates it leaves out), in 720x480 pixels: the left and
/// right edges `x1`, `x2`, the top and bottom `y1`, `y2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextBox {
    pub x1: i64,
    pub x2: i64,
    pub y1: i64,
    pub y2: i64,
}

/// One cue: its start and duration (milliseconds), its text as the
/// demuxer gives it to the decoder, and a SubRip text box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPacket {
    pub start_ms: i64,
    /// Negative when its end comes before its start.
    pub duration_ms: i64,
    /// Where its timing line starts in the file (orders equal times).
    pub file_position: usize,
    pub text: String,
    pub text_box: Option<TextBox>,
}

/// Sorts and cleans up a demuxer's packets as libavformat's queue does.
pub fn finalize(packets: &mut Vec<TextPacket>) {
    packets.sort_by_key(|packet| (packet.start_ms, packet.file_position));
    for index in 0..packets.len().saturating_sub(1) {
        if packets[index].duration_ms < 0 {
            packets[index].duration_ms = packets[index + 1].start_ms - packets[index].start_ms;
        }
    }
    packets.dedup_by(|later, kept| {
        later.start_ms == kept.start_ms
            && later.duration_ms == kept.duration_ms
            && later.text == kept.text
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(start_ms: i64, duration_ms: i64, file_position: usize, text: &str) -> TextPacket {
        TextPacket {
            start_ms,
            duration_ms,
            file_position,
            text: text.to_owned(),
            text_box: None,
        }
    }

    #[test]
    fn packets_are_sorted_fixed_and_deduplicated() {
        let mut packets = vec![
            packet(3000, 500, 0, "later"),
            packet(1000, -1, 10, "open ended"),
            packet(2000, 500, 20, "twice"),
            packet(2000, 500, 30, "twice"),
        ];
        finalize(&mut packets);
        assert_eq!(
            packets,
            vec![
                packet(1000, 1000, 10, "open ended"),
                packet(2000, 500, 20, "twice"),
                packet(3000, 500, 0, "later"),
            ],
            "sorted, the negative duration runs to the next, the repeat gone"
        );
    }
}
