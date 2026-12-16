//! `Mpeg4Headers`: MPEG-4 part 2 visual object sequence, visual object and
//! video object layer headers before the first VOP, as the decoder reads
//! them (`ff_mpeg4_decode_picture_header`).

use crate::bit_reader::BitReader;
use crate::mpeg_video::start_codes;
use crate::rational::Rational;

const VISUAL_OBJECT_SEQUENCE: u8 = 0xB0;
const VISUAL_OBJECT: u8 = 0xB5;
const VOP: u8 = 0xB6;
/// Video object layer start codes.
const LAYERS: std::ops::RangeInclusive<u8> = 0x20..=0x2F;
/// `VOT_VIDEO_ID`, `VOT_STILL_TEXTURE_ID`.
const VIDEO_OBJECT_TYPES: [u32; 2] = [1, 2];
/// `FF_ASPECT_EXTENDED`.
const ASPECT_EXTENDED: u32 = 15;
const RECTANGULAR: u32 = 0;
const BINARY_ONLY: u32 = 2;
const GRAY_SCALE: u32 = 3;

/// The headers' values the stream parameters come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mpeg4Headers {
    pub profile_level: Option<(u32, u32)>,
    /// Range (1 limited, 2 full) and, when described, primaries, transfer
    /// and matrix.
    pub range: Option<u32>,
    pub colour_description: Option<(u32, u32, u32)>,
    pub sample_aspect_ratio: Option<Rational>,
    pub size: Option<(u32, u32)>,
}

impl Mpeg4Headers {
    /// Reads `extradata`, then the first packet up to its first VOP.
    /// `None` without a video object layer.
    #[must_use]
    pub fn read(extradata: &[u8], first_packet: &[u8]) -> Option<Self> {
        let mut headers = Self::default();
        let mut has_layer = false;
        for data in [extradata, first_packet] {
            for (code, unit) in start_codes::units(data) {
                let mut bits = BitReader::new(unit);
                match code {
                    VISUAL_OBJECT_SEQUENCE => {
                        let (profile, level) = (bits.read(4)?, bits.read(4)?);
                        // Simple profile level 0 is coded as 8.
                        let level = if profile == 0 && level == 8 { 0 } else { level };
                        headers.profile_level = Some((profile, level));
                    }
                    VISUAL_OBJECT => headers.read_visual_object(&mut bits),
                    code if LAYERS.contains(&code) => {
                        has_layer |= headers.read_layer(&mut bits).is_some();
                    }
                    VOP => break,
                    _ => {}
                }
            }
        }
        has_layer.then_some(headers)
    }

    fn read_visual_object(&mut self, bits: &mut BitReader<'_>) {
        let mut read = || -> Option<()> {
            if bits.flag()? {
                bits.skip(4 + 3)?;
            }
            if VIDEO_OBJECT_TYPES.contains(&bits.read(4)?) && bits.flag()? {
                bits.skip(3)?; // video format
                self.range = Some(if bits.flag()? { 2 } else { 1 });
                if bits.flag()? {
                    self.colour_description = Some((bits.read(8)?, bits.read(8)?, bits.read(8)?));
                }
            }
            Some(())
        };
        let _ = read();
    }

    /// `decode_vol_header` up to the size: aspect ratio and dimensions.
    fn read_layer(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        bits.skip(1 + 8)?; // random access, object type
        let version = if bits.flag()? {
            let version = bits.read(4)?;
            bits.skip(3)?;
            version
        } else {
            1
        };
        let aspect = bits.read(4)?;
        self.sample_aspect_ratio = Some(if aspect == ASPECT_EXTENDED {
            Rational {
                num: i64::from(bits.read(8)?),
                den: i64::from(bits.read(8)?),
            }
        } else {
            h263_pixel_aspect(aspect)
        });
        if bits.flag()? {
            bits.skip(2 + 1)?; // chroma format, low delay
            if bits.flag()? {
                bits.skip(79)?; // VBV parameters
            }
        }
        let shape = bits.read(2)?;
        if shape == GRAY_SCALE && version != 1 {
            bits.skip(4)?;
        }
        bits.skip(1)?;
        let resolution = bits.read(16)?;
        if resolution == 0 {
            return None;
        }
        bits.skip(1)?;
        if bits.flag()? {
            // av_log2(resolution - 1) + 1, at least 1.
            let increment_bits = (32 - (resolution - 1).leading_zeros()).max(1);
            bits.skip(usize::try_from(increment_bits).ok()?)?;
        }
        if shape != BINARY_ONLY && shape == RECTANGULAR {
            bits.skip(1)?;
            let width = bits.read(13)?;
            bits.skip(1)?;
            let height = bits.read(13)?;
            if width != 0 && height != 0 {
                self.size = Some((width, height));
            }
        }
        Some(())
    }
}

/// `ff_h263_pixel_aspect`.
fn h263_pixel_aspect(index: u32) -> Rational {
    let (num, den) = match index {
        1 => (1, 1),
        2 => (12, 11),
        3 => (10, 11),
        4 => (16, 11),
        5 => (40, 33),
        _ => (0, 1),
    };
    Rational { num, den }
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
    fn simple_profile_level_zero_and_pixel_aspect() {
        let mut data = vec![0, 0, 1, VISUAL_OBJECT_SEQUENCE, 0x08];
        data.extend([0, 0, 1, 0x20]);
        // Random access, type 1, no identifier, aspect 4 (16:11), no
        // control parameters, rectangular, marker, resolution 25, marker,
        // no fixed rate, marker, 176, marker, 144, marker.
        data.extend(bytes(
            "0 00000001 0 0100 0 00 1 0000000000011001 1 0 1 0000010110000 1 0000010010000 1",
        ));
        let headers = Mpeg4Headers::read(&data, &[]).expect("headers");
        assert_eq!(headers.profile_level, Some((0, 0)), "level 8 is level 0");
        assert_eq!(
            headers.sample_aspect_ratio,
            Some(Rational { num: 16, den: 11 })
        );
        assert_eq!(headers.size, Some((176, 144)));
    }
}
