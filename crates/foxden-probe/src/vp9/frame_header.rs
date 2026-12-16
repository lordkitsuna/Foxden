//! `FrameHeader`: the start of a VP9 uncompressed frame header, as far as
//! ffmpeg's decoder takes stream parameters from it (`decode_frame_header`,
//! `read_colorspace_details` in `vp9.c`).

use crate::bit_reader::BitReader;

/// `VP9_SYNCCODE`.
const SYNC_CODE: u32 = 0x49_8342;
/// The colour space field to `AVColorSpace` (6 is reserved, 7 RGB).
const COLOUR_SPACES: [u32; 8] = [2, 5, 1, 6, 7, 9, 3, 0];
/// `AVCOL_SPC_RGB`.
const RGB: u32 = 0;

/// A key frame's (or profile-0 intra-only frame's) stream parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub profile: u32,
    pub bit_depth: u32,
    /// `AVColorSpace`.
    pub colour_space: u32,
    pub full_range: bool,
    /// Chroma subsampled horizontally and vertically.
    pub subsampling: (bool, bool),
    pub width: u32,
    pub height: u32,
}

impl FrameHeader {
    /// The header of the first frame in `packet` (a superframe's frames
    /// are listed in an index at its end). `None` for frames that carry
    /// no colour details, or that ffmpeg rejects.
    #[must_use]
    pub fn parse_packet(packet: &[u8]) -> Option<Self> {
        Self::parse(first_frame(packet))
    }

    fn parse(frame: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(frame);
        if bits.read(2)? != 2 {
            return None;
        }
        let mut profile = bits.read(1)? | (bits.read(1)? << 1);
        if profile == 3 {
            profile += bits.read(1)?;
        }
        if profile > 3 || bits.flag()? {
            return None; // unsupported, or showing an existing frame
        }
        let key_frame = !bits.flag()?;
        let invisible = !bits.flag()?;
        let error_resilient = bits.flag()?;
        let mut header = Self {
            profile,
            bit_depth: 8,
            colour_space: 5,
            full_range: false,
            subsampling: (true, true),
            width: 0,
            height: 0,
        };
        if key_frame {
            if bits.read(24)? != SYNC_CODE {
                return None;
            }
            header.read_colour_details(&mut bits)?;
        } else {
            let intra_only = invisible && bits.flag()?;
            if !error_resilient {
                bits.skip(2)?; // reset context
            }
            if !intra_only || bits.read(24)? != SYNC_CODE {
                return None;
            }
            if profile >= 1 {
                header.read_colour_details(&mut bits)?;
            }
            bits.skip(8)?; // refresh mask
        }
        header.width = bits.read(16)? + 1;
        header.height = bits.read(16)? + 1;
        Some(header)
    }

    fn read_colour_details(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        let depth_index = if self.profile <= 1 {
            0
        } else {
            1 + bits.read(1)?
        };
        self.bit_depth = 8 + depth_index * 2;
        self.colour_space = COLOUR_SPACES[usize::try_from(bits.read(3)?).ok()?];
        if self.colour_space == RGB {
            self.full_range = true;
            self.subsampling = (false, false);
            // RGB needs profile 1 or 3, and a clear reserved bit.
            return (self.profile & 1 == 1 && !bits.flag()?).then_some(());
        }
        self.full_range = bits.flag()?;
        if self.profile & 1 == 1 {
            self.subsampling = (bits.flag()?, bits.flag()?);
            if self.subsampling == (true, true) || bits.flag()? {
                return None;
            }
        }
        Some(())
    }
}

/// A superframe's first frame, or the whole packet.
fn first_frame(packet: &[u8]) -> &[u8] {
    let Some(&marker) = packet.last() else {
        return packet;
    };
    if marker & 0xE0 != 0xC0 {
        return packet;
    }
    let size_bytes = usize::from((marker >> 3) & 3) + 1;
    let frames = usize::from(marker & 7) + 1;
    let index_length = 2 + size_bytes * frames;
    if packet.len() < index_length || packet[packet.len() - index_length] != marker {
        return packet;
    }
    let index = &packet[packet.len() - index_length + 1..];
    let size = index[..size_bytes]
        .iter()
        .rev()
        .fold(0_usize, |size, byte| (size << 8) | usize::from(*byte));
    packet.get(..size).unwrap_or(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superframe_index() {
        // Two frames of 3 and 1 bytes, one size byte each.
        let packet = [1, 2, 3, 4, 0xC1, 3, 1, 0xC1];
        assert_eq!(first_frame(&packet), [1, 2, 3]);
        assert_eq!(first_frame(&[1, 2, 3]), [1, 2, 3]);
    }

    #[test]
    fn key_frame_profile_two() {
        // Marker, profile 2 (low bit 0, high bit 1), not existing, key
        // frame, shown, not error resilient; sync code; 12-bit; BT.2020;
        // full range; 160x90.
        let mut bits = String::from("10") + "0" + "1" + "0" + "0" + "1" + "0";
        bits += &format!("{SYNC_CODE:024b}");
        bits += "1"; // 12-bit
        bits += "101"; // BT.2020
        bits += "1";
        bits += &format!("{:016b}{:016b}", 159, 89);
        while !bits.len().is_multiple_of(8) {
            bits.push('0');
        }
        let bytes: Vec<u8> = bits
            .as_bytes()
            .chunks(8)
            .map(|chunk| {
                u8::from_str_radix(std::str::from_utf8(chunk).expect("ascii"), 2).expect("bits")
            })
            .collect();
        let header = FrameHeader::parse(&bytes).expect("header");
        assert_eq!(
            (
                header.profile,
                header.bit_depth,
                header.colour_space,
                header.full_range
            ),
            (2, 12, 9, true)
        );
        assert_eq!((header.width, header.height), (160, 90));
    }
}
