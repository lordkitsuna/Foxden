//! `CommonVui`: the start of the VUI that H.264 and HEVC share
//! (`ff_h2645_decode_common_vui_params`).

use crate::bit_reader::BitReader;
use crate::rational::Rational;
use crate::video_params::Colour;

/// `aspect_ratio_idc` for a ratio given explicitly.
const EXTENDED_SAR: u32 = 255;

/// The shared VUI fields ffprobe's values come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommonVui {
    /// The sample aspect ratio; `None` for an unknown `aspect_ratio_idc`.
    pub sar: Option<Rational>,
    pub video_signal_type: bool,
    pub full_range: bool,
    /// Primaries, transfer, matrix, when described.
    pub colour_description: Option<(u32, u32, u32)>,
}

impl CommonVui {
    /// Reads the fields up to and including the chroma sample locations.
    pub fn read(bits: &mut BitReader<'_>) -> Option<Self> {
        let mut vui = Self {
            sar: Some(Rational { num: 0, den: 1 }),
            ..Self::default()
        };
        if bits.flag()? {
            let index = bits.read(8)?;
            vui.sar = if index == EXTENDED_SAR {
                Some(Rational {
                    num: i64::from(bits.read(16)?),
                    den: i64::from(bits.read(16)?),
                })
            } else {
                pixel_aspect(index)
            };
        }
        if bits.flag()? {
            bits.skip(1)?; // overscan appropriate
        }
        vui.video_signal_type = bits.flag()?;
        if vui.video_signal_type {
            bits.skip(3)?; // video format
            vui.full_range = bits.flag()?;
            if bits.flag()? {
                vui.colour_description = Some((bits.read(8)?, bits.read(8)?, bits.read(8)?));
            }
        }
        if bits.flag()? {
            bits.ue()?;
            bits.ue()?; // chroma sample locations
        }
        Some(vui)
    }

    /// The colour the VUI signals: range with the signal type, the rest
    /// when described (unnamed values unspecified).
    #[must_use]
    pub fn colour(&self) -> Colour {
        let mut colour = Colour::default();
        if self.video_signal_type {
            colour.range = Some(if self.full_range { 2 } else { 1 });
            if let Some((primaries, transfer, matrix)) = self.colour_description {
                colour = Colour {
                    range: colour.range,
                    ..Colour::named(primaries, transfer, matrix)
                };
            }
        }
        colour
    }
}

/// `ff_h2645_pixel_aspect`.
fn pixel_aspect(index: u32) -> Option<Rational> {
    const TABLE: [(i64, i64); 17] = [
        (0, 1),
        (1, 1),
        (12, 11),
        (10, 11),
        (16, 11),
        (40, 33),
        (24, 11),
        (20, 11),
        (32, 11),
        (80, 33),
        (18, 11),
        (15, 11),
        (64, 33),
        (160, 99),
        (4, 3),
        (3, 2),
        (2, 1),
    ];
    let (num, den) = TABLE.get(usize::try_from(index).ok()?).copied()?;
    Some(Rational { num, den })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_signal_type_and_colour() {
        // Index 14 (4:3); signal type with full range and BT.709.
        let data = [0x87, 0x23, 0x01, 0x01, 0x01, 0x00];
        let mut bits = BitReader::new(&data);
        let vui = CommonVui::read(&mut bits).expect("vui");
        assert_eq!(vui.sar, Some(Rational { num: 4, den: 3 }));
        assert_eq!(
            vui.colour(),
            Colour {
                range: Some(2),
                primaries: Some(1),
                transfer: Some(1),
                matrix: Some(1),
            }
        );
    }
}
