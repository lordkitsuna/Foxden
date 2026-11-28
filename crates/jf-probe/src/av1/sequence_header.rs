//! `SequenceHeader`: an AV1 sequence header OBU, as far as the stream
//! parameters need it (AV1 specification 5.5).

use crate::bit_reader::BitReader;

/// `OBU_SEQUENCE_HEADER`.
const OBU_SEQUENCE_HEADER: u8 = 1;
/// `CP_BT_709`, `TC_SRGB`, `MC_IDENTITY`, and "unspecified".
const PRIMARIES_BT709: u32 = 1;
const TRANSFER_SRGB: u32 = 13;
const MATRIX_IDENTITY: u32 = 0;
const UNSPECIFIED: u32 = 2;

/// The sequence header fields ffprobe's values come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one per header flag")]
pub struct SequenceHeader {
    pub profile: u32,
    /// `seq_level_idx[0]`.
    pub level: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub bit_depth: u32,
    pub mono_chrome: bool,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
    pub primaries: u32,
    pub transfer: u32,
    pub matrix: u32,
    pub full_range: bool,
}

impl SequenceHeader {
    /// The first sequence header among `obus` (a run of OBUs, each with a
    /// size field or running to the end).
    #[must_use]
    pub fn find(obus: &[u8]) -> Option<Self> {
        let mut at = 0;
        while at < obus.len() {
            let header = obus[at];
            let kind = (header >> 3) & 0xF;
            let mut start = at + 1 + usize::from((header >> 2) & 1);
            let size = if header & 2 != 0 {
                let (size, length) = leb128(obus.get(start..)?)?;
                start += length;
                size
            } else {
                obus.len().checked_sub(start)?
            };
            let payload = obus.get(start..start.checked_add(size)?)?;
            if kind == OBU_SEQUENCE_HEADER {
                return Self::parse(payload);
            }
            at = start + size;
        }
        None
    }

    /// Parses a sequence header OBU's payload.
    #[must_use]
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(payload);
        let mut header = Self {
            profile: bits.read(3)?,
            ..Self::default()
        };
        bits.skip(1)?; // still picture
        let reduced = bits.flag()?;
        if reduced {
            header.level = bits.read(5)?;
        } else {
            header.read_operating_points(&mut bits)?;
        }
        let width_bits = usize::try_from(bits.read(4)?).ok()? + 1;
        let height_bits = usize::try_from(bits.read(4)?).ok()? + 1;
        header.max_width = bits.read(width_bits)?.checked_add(1)?;
        header.max_height = bits.read(height_bits)?.checked_add(1)?;
        if !reduced && bits.flag()? {
            bits.skip(4 + 3)?; // frame id lengths
        }
        bits.skip(3)?; // 128x128 superblocks, filter intra, intra edge filter
        if !reduced {
            bits.skip(4)?; // interintra, masked compound, warped motion, dual filter
            let order_hint = bits.flag()?;
            if order_hint {
                bits.skip(2)?; // jnt comp, ref frame MVs
            }
            let screen_content = if bits.flag()? { 2 } else { bits.read(1)? };
            if screen_content > 0 && !bits.flag()? {
                bits.skip(1)?; // force integer MV
            }
            if order_hint {
                bits.skip(3)?;
            }
        }
        bits.skip(3)?; // superres, CDEF, restoration
        header.read_color_config(&mut bits)?;
        Some(header)
    }

    /// Timing, decoder model and operating points; keeps the first
    /// operating point's level.
    fn read_operating_points(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        let mut decoder_model = false;
        let mut delay_length = 0;
        if bits.flag()? {
            bits.skip(64)?; // display tick, time scale
            if bits.flag()? {
                uvlc(bits)?;
            }
            decoder_model = bits.flag()?;
            if decoder_model {
                delay_length = usize::try_from(bits.read(5)?).ok()? + 1;
                bits.skip(32 + 5 + 5)?;
            }
        }
        let display_delay = bits.flag()?;
        let count = bits.read(5)? + 1;
        for index in 0..count {
            bits.skip(12)?; // operating point idc
            let level = bits.read(5)?;
            if index == 0 {
                self.level = level;
            }
            if level > 7 {
                bits.skip(1)?; // tier
            }
            if decoder_model && bits.flag()? {
                bits.skip(2 * delay_length + 1)?;
            }
            if display_delay && bits.flag()? {
                bits.skip(4)?;
            }
        }
        Some(())
    }

    /// `color_config()`.
    fn read_color_config(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        let high_bit_depth = bits.flag()?;
        self.bit_depth = match (self.profile, high_bit_depth) {
            (2, true) if bits.flag()? => 12,
            (_, true) => 10,
            _ => 8,
        };
        self.mono_chrome = self.profile != 1 && bits.flag()?;
        (self.primaries, self.transfer, self.matrix) = if bits.flag()? {
            (bits.read(8)?, bits.read(8)?, bits.read(8)?)
        } else {
            (UNSPECIFIED, UNSPECIFIED, UNSPECIFIED)
        };
        if self.mono_chrome {
            self.full_range = bits.flag()?;
            (self.subsampling_x, self.subsampling_y) = (true, true);
            return Some(());
        }
        if self.is_srgb() {
            self.full_range = true;
            return Some(());
        }
        self.full_range = bits.flag()?;
        (self.subsampling_x, self.subsampling_y) = match self.profile {
            0 => (true, true),
            1 => (false, false),
            _ if self.bit_depth == 12 => {
                let horizontal = bits.flag()?;
                (horizontal, horizontal && bits.flag()?)
            }
            _ => (true, false),
        };
        Some(())
    }

    /// BT.709 primaries with the sRGB transfer and identity matrix: RGB.
    #[must_use]
    pub fn is_srgb(&self) -> bool {
        self.primaries == PRIMARIES_BT709
            && self.transfer == TRANSFER_SRGB
            && self.matrix == MATRIX_IDENTITY
    }
}

/// `leb128()`: a value and the bytes it took.
fn leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0_u64;
    for (index, byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (index * 7);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, index + 1));
        }
    }
    None
}

/// `uvlc()`.
fn uvlc(bits: &mut BitReader<'_>) -> Option<u32> {
    let mut zeros = 0;
    while !bits.flag()? {
        zeros += 1;
        if zeros >= 32 {
            return Some(u32::MAX);
        }
    }
    let rest = if zeros == 0 { 0 } else { bits.read(zeros)? };
    Some(rest + ((1_u32 << zeros) - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(bits: &str) -> Vec<u8> {
        let mut bits = bits.replace(' ', "");
        while !bits.len().is_multiple_of(8) {
            bits.push('0');
        }
        bits.as_bytes()
            .chunks(8)
            .map(|chunk| {
                chunk
                    .iter()
                    .fold(0_u8, |byte, bit| (byte << 1) | u8::from(*bit == b'1'))
            })
            .collect()
    }

    #[test]
    fn leb128_sizes() {
        assert_eq!(leb128(&[0x05]), Some((5, 1)));
        assert_eq!(leb128(&[0x80, 0x01]), Some((128, 2)));
        assert_eq!(leb128(&[0x80]), None);
    }

    #[test]
    fn reduced_still_picture_headers() {
        // Profile 2, still, reduced, level 9; 8-bit width and height
        // fields: 160x90; three tool flags, three more; high bit depth and
        // twelve-bit; not mono; no colour description; full range;
        // subsampled horizontally only.
        let header = SequenceHeader::parse(&bytes(
            "010 1 1 01001 0111 0111 10011111 01011001 000 000 1 1 0 0 1 1 0",
        ))
        .expect("header");
        assert_eq!((header.profile, header.level), (2, 9));
        assert_eq!((header.max_width, header.max_height), (160, 90));
        assert_eq!(header.bit_depth, 12);
        assert!(header.full_range, "full range");
        assert_eq!((header.subsampling_x, header.subsampling_y), (true, false));
        // The same as an OBU with a size field.
        let payload = bytes("010 1 1 01001 0111 0111 10011111 01011001 000 000 1 1 0 0 1 1 0");
        let mut obu = vec![0b0000_1010, u8::try_from(payload.len()).expect("small")];
        obu.extend(&payload);
        assert_eq!(SequenceHeader::find(&obu), Some(header));
        let ten_bit = SequenceHeader::parse(&bytes(
            "010 1 1 01001 0111 0111 10011111 01011001 000 000 1 0 0 0 1",
        ))
        .expect("header");
        assert_eq!(ten_bit.bit_depth, 10);
    }
}
