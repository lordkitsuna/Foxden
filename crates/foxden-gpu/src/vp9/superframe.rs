//! `Superframe`: a VP9 packet's frames (Annex B: frames joined, an index
//! of their sizes at the end).

use crate::decode_error::DecodeError;

/// `superframe_marker` in the index's first and last byte.
const MARKER: u8 = 0b110;

/// The frames of one packet, in decode order.
pub(crate) struct Superframe<'data> {
    pub(crate) frames: Vec<&'data [u8]>,
}

impl<'data> Superframe<'data> {
    /// Splits `packet` at its superframe index, if it has one; a packet
    /// without is one frame.
    pub(crate) fn try_new(packet: &'data [u8]) -> Result<Self, DecodeError> {
        let invalid = |message: &str| DecodeError::InvalidStream(message.to_owned());
        let last = *packet
            .last()
            .ok_or_else(|| invalid("an empty VP9 packet"))?;
        let size_bytes = usize::from((last >> 3) & 0x03) + 1;
        let index_length = if last >> 5 == MARKER {
            let frames = usize::from(last & 0x07) + 1;
            2 + size_bytes * frames
        } else {
            0
        };
        let has_index = index_length > 0
            && packet.len() >= index_length
            && packet[packet.len() - index_length] == last;
        if !has_index {
            return Ok(Self {
                frames: vec![packet],
            });
        }
        let index_start = packet.len() - index_length;
        let sizes = &packet[index_start + 1..packet.len() - 1];
        let mut frames = Vec::with_capacity(sizes.len() / size_bytes);
        let mut offset = 0_usize;
        for size in sizes.chunks_exact(size_bytes) {
            let mut length = 0_usize;
            for (shift, byte) in size.iter().enumerate() {
                length |= usize::from(*byte) << (8 * shift);
            }
            let end = offset
                .checked_add(length)
                .filter(|end| *end <= index_start)
                .ok_or_else(|| invalid("VP9 superframe sizes past the packet"))?;
            if length > 0 {
                frames.push(&packet[offset..end]);
            }
            offset = end;
        }
        Ok(Self { frames })
    }
}

#[cfg(test)]
mod tests {
    use super::Superframe;

    #[test]
    fn a_packet_without_an_index_is_one_frame() {
        let packet = [0x82, 0x49, 0x83];
        let split = Superframe::try_new(&packet).expect("a packet");
        assert_eq!(split.frames, [&packet[..]], "the whole packet");
    }

    #[test]
    fn an_index_splits_the_packet() {
        // Frames of 3 and 1 bytes, one byte per size: marker 0b110,
        // size bytes 0 (one), frames 1 (two).
        let packet = [1, 2, 3, 4, 0xC1, 3, 1, 0xC1];
        let split = Superframe::try_new(&packet).expect("a superframe");
        assert_eq!(split.frames, [&[1, 2, 3][..], &[4][..]], "two frames");
    }

    #[test]
    fn bad_packets_are_errors() {
        assert!(Superframe::try_new(&[]).is_err(), "empty");
        assert!(
            Superframe::try_new(&[1, 0xC1, 9, 1, 0xC1]).is_err(),
            "sizes past the packet"
        );
        let short = Superframe::try_new(&[0xC0]).expect("too short to have an index");
        assert_eq!(short.frames.len(), 1, "one frame");
    }
}
