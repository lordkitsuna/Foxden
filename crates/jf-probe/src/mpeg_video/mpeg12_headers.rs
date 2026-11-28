//! `Mpeg12Headers`: the MPEG-1/2 sequence header and extensions in force
//! at the first picture, as the decoder reads them (`mpeg1_decode_sequence`,
//! `mpeg_decode_sequence_extension`, `mpeg_decode_sequence_display_extension`)
//! and the parser takes the field order (`mpegvideo_extract_headers`).

use crate::bit_reader::BitReader;
use crate::mpeg_video::start_codes;
use crate::video_params::FieldOrder;

const PICTURE: u8 = 0x00;
const SEQUENCE_HEADER: u8 = 0xB3;
const EXTENSION: u8 = 0xB5;
/// Extension types.
const SEQUENCE_EXTENSION: u32 = 1;
const SEQUENCE_DISPLAY_EXTENSION: u32 = 2;
const PICTURE_CODING_EXTENSION: u32 = 8;
/// `0x3FFFF`: a variable bit rate.
const VARIABLE_BIT_RATE: u64 = 0x3_FFFF;

/// The headers' values the stream parameters come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mpeg12Headers {
    pub width: u32,
    pub height: u32,
    pub aspect_ratio_info: u32,
    /// Units of 400 bit/s, with the extension's high bits.
    pub bit_rate: u64,
    /// Bits (`rc_buffer_size`).
    pub buffer_size: u64,
    /// `(profile, level)` from a sequence extension: MPEG-2.
    pub profile_level: Option<(u32, u32)>,
    pub chroma_format: u32,
    pub progressive_sequence: bool,
    /// Primaries, transfer, matrix from a sequence display extension.
    pub colour_description: Option<(u32, u32, u32)>,
    /// The display extension's size, times 16 (`pan_scan`).
    pub pan_scan: (u32, u32),
    /// The first packet's field order, as the parser sees it.
    pub field_order: Option<FieldOrder>,
    /// `vbv_delay` of the first packet's last picture (the parser's).
    pub packet_vbv_delay: Option<u32>,
}

impl Mpeg12Headers {
    /// Reads `extradata` (decoded first) and the first packet up to its
    /// first picture's slices. `None` without a sequence header.
    #[must_use]
    pub fn read(extradata: &[u8], first_packet: &[u8]) -> Option<Self> {
        let mut headers = Self::default();
        let mut seen_sequence = false;
        for (index, data) in [extradata, first_packet].into_iter().enumerate() {
            let in_packet = index == 1;
            let mut picture_extensions = 0;
            let mut first_field = None;
            let mut packet_order = None;
            for (code, unit) in start_codes::units(data) {
                match code {
                    SEQUENCE_HEADER => seen_sequence |= headers.read_sequence(unit).is_some(),
                    EXTENSION => {
                        let mut bits = BitReader::new(unit);
                        match bits.read(4)? {
                            SEQUENCE_EXTENSION => headers.read_sequence_extension(&mut bits)?,
                            SEQUENCE_DISPLAY_EXTENSION => {
                                headers.read_display_extension(&mut bits)?
                            }
                            PICTURE_CODING_EXTENSION if in_packet => {
                                let (order, structure) = headers.picture_field_order(unit)?;
                                if picture_extensions == 0 {
                                    first_field = match structure {
                                        1 => Some(FieldOrder::TopFirst),
                                        2 => Some(FieldOrder::BottomFirst),
                                        _ => None,
                                    };
                                }
                                packet_order = Some(order);
                                picture_extensions += 1;
                            }
                            _ => {}
                        }
                    }
                    PICTURE => {
                        // Temporal reference and picture type, then the delay.
                        let mut bits = BitReader::new(unit);
                        let delay = bits.skip(13).and_then(|()| bits.read(16));
                        if in_packet {
                            headers.packet_vbv_delay = delay;
                        }
                    }
                    0x01..=0xAF if in_packet => break,
                    _ => {}
                }
            }
            if in_packet {
                headers.field_order = if headers.profile_level.is_none() {
                    Some(FieldOrder::Progressive)
                } else if picture_extensions > 1 {
                    first_field
                } else {
                    packet_order
                };
            }
        }
        seen_sequence.then_some(headers)
    }

    fn read_sequence(&mut self, unit: &[u8]) -> Option<()> {
        let mut bits = BitReader::new(unit);
        let (width, height) = (bits.read(12)?, bits.read(12)?);
        if width == 0 || height == 0 {
            return None;
        }
        self.aspect_ratio_info = bits.read(4)?;
        if self.aspect_ratio_info == 0 {
            return None;
        }
        (self.width, self.height) = (width, height);
        bits.skip(4)?; // frame rate
        self.bit_rate = u64::from(bits.read(18)?);
        bits.skip(1)?; // marker
        self.buffer_size = u64::from(bits.read(10)?) * 1024 * 16;
        Some(())
    }

    fn read_sequence_extension(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        bits.skip(1)?; // escape
        self.profile_level = Some((bits.read(3)?, bits.read(4)?));
        self.progressive_sequence = bits.flag()?;
        self.chroma_format = bits.read(2)?.max(1);
        self.width |= bits.read(2)? << 12;
        self.height |= bits.read(2)? << 12;
        self.bit_rate += u64::from(bits.read(12)?) << 18;
        bits.skip(1)?; // marker
        self.buffer_size += (u64::from(bits.read(8)?) * 1024 * 16) << 10;
        Some(())
    }

    fn read_display_extension(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        bits.skip(3)?; // video format
        if bits.flag()? {
            self.colour_description = Some((bits.read(8)?, bits.read(8)?, bits.read(8)?));
        }
        let width = bits.read(14)?;
        bits.skip(1)?;
        let height = bits.read(14)?;
        self.pan_scan = (16 * width, 16 * height);
        Some(())
    }

    /// The parser's field order for a picture coding extension, and the
    /// picture structure.
    fn picture_field_order(&self, unit: &[u8]) -> Option<(FieldOrder, u8)> {
        let (&structure_byte, &flags, &frame) = (unit.get(2)?, unit.get(3)?, unit.get(4)?);
        let top_field_first = flags & 0x80 != 0;
        let progressive_frame = frame & 0x80 != 0;
        let order = if !self.progressive_sequence && !progressive_frame {
            if top_field_first {
                FieldOrder::TopFirst
            } else {
                FieldOrder::BottomFirst
            }
        } else {
            FieldOrder::Progressive
        };
        Some((order, structure_byte & 3))
    }

    /// The stream bit rate the decoder (MPEG-1) or parser sets, in bit/s.
    /// The decoder checks the VBV delay of the picture before the first
    /// one, which is still 0, so any MPEG-1 rate counts; the parser takes
    /// a constant MPEG-1 rate, or any rate with a real VBV delay.
    #[must_use]
    pub fn stream_bit_rate(&self, parsed: bool) -> Option<u64> {
        let mpeg1 = self.profile_level.is_none();
        let decoder = mpeg1 && self.bit_rate != 0;
        let real_delay = self.packet_vbv_delay.is_some_and(|delay| delay != 0xFFFF);
        let parser = parsed
            && self.bit_rate != 0
            && ((mpeg1 && self.bit_rate != VARIABLE_BIT_RATE) || real_delay);
        (decoder || parser).then_some(self.bit_rate * 400)
    }

    /// `rc_max_rate` in bit/s: MPEG-2 with a constant rate only.
    #[must_use]
    pub fn max_bit_rate(&self) -> u64 {
        if self.profile_level.is_some() && self.bit_rate != 0 && self.bit_rate != VARIABLE_BIT_RATE
        {
            self.bit_rate * 400
        } else {
            0
        }
    }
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

    fn unit(code: u8, body: &[u8]) -> Vec<u8> {
        let mut unit = vec![0, 0, 1, code];
        unit.extend(body);
        unit
    }

    #[test]
    fn interlaced_mpeg2_with_buffer_extension() {
        // 720x576, 4:3, 25 fps, variable rate, VBV size 112.
        let mut stream = unit(
            SEQUENCE_HEADER,
            &bytes("001011010000 001001000000 0010 0011 111111111111111111 1 0001110000 0 0 0"),
        );
        // Main@Main, interlaced 4:2:0, VBV extension 1.
        stream.extend(unit(
            EXTENSION,
            &bytes("0001 0 100 1000 0 01 00 00 000000000000 1 00000001 0 00 00000"),
        ));
        stream.extend(unit(PICTURE, &bytes("0000000000 001 0001001000110100")));
        // Picture coding extension: frame picture, top field first, not
        // progressive.
        stream.extend(unit(EXTENSION, &[0x80, 0, 3, 0x80, 0]));
        stream.extend(unit(0x01, &[0]));
        let headers = Mpeg12Headers::read(&[], &stream).expect("headers");
        assert_eq!((headers.width, headers.height), (720, 576));
        assert_eq!(headers.profile_level, Some((4, 8)));
        assert_eq!(headers.buffer_size, 112 * 16_384 + (16_384 << 10));
        assert_eq!(headers.field_order, Some(FieldOrder::TopFirst));
        assert_eq!(headers.max_bit_rate(), 0, "variable rate");
        assert_eq!(
            headers.stream_bit_rate(true),
            Some(VARIABLE_BIT_RATE * 400),
            "a real VBV delay makes the parser set it"
        );
        assert_eq!(headers.stream_bit_rate(false), None);
    }
}
