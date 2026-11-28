//! `HevcConfig`: the codec's extradata, either an `hvcC` record or Annex B
//! NAL units (`ff_hevc_decode_extradata`).

use crate::nal_units;

/// `hvcC` bytes before the NAL unit arrays.
const HEADER_LENGTH: usize = 23;

/// Extradata NAL units and how samples frame theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HevcConfig {
    /// Bytes in each sample NAL length prefix; 0 for Annex B.
    pub nal_length_size: usize,
    /// The NAL units, with their two header bytes, in file order.
    pub nal_units: Vec<Vec<u8>>,
}

impl HevcConfig {
    /// Parses extradata. An `hvcC` record starts with version 1 (or 0
    /// before the standard, when it can't be a start code).
    #[must_use]
    pub fn parse(extradata: &[u8]) -> Self {
        let is_hvcc = extradata.len() >= HEADER_LENGTH
            && (extradata[0] == 1
                || (extradata[0] == 0 && (extradata[1] != 0 || extradata[2] > 1)));
        if !is_hvcc {
            return Self {
                nal_length_size: 0,
                nal_units: nal_units::annex_b(extradata)
                    .into_iter()
                    .map(<[u8]>::to_vec)
                    .collect(),
            };
        }
        let mut config = Self {
            nal_length_size: usize::from(extradata[21] & 3) + 1,
            nal_units: Vec::new(),
        };
        let mut at = HEADER_LENGTH;
        // A unit running past the end stops the arrays, as in ffmpeg.
        'arrays: for _ in 0..extradata[22] {
            let Some(&[_, high, low]) = extradata.get(at..at + 3) else {
                break;
            };
            at += 3;
            for _ in 0..u16::from_be_bytes([high, low]) {
                let Some(&[high, low]) = extradata.get(at..at + 2) else {
                    break 'arrays;
                };
                let length = usize::from(u16::from_be_bytes([high, low]));
                let Some(unit) = extradata.get(at + 2..at + 2 + length) else {
                    break 'arrays;
                };
                config.nal_units.push(unit.to_vec());
                at += 2 + length;
            }
        }
        config
    }

    /// The NAL units of a sample framed as this configuration says.
    #[must_use]
    pub fn sample_units<'data>(&self, sample: &'data [u8]) -> Vec<&'data [u8]> {
        if self.nal_length_size == 0 {
            nal_units::annex_b(sample)
        } else {
            nal_units::length_prefixed(sample, self.nal_length_size)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hvcc_arrays_and_annex_b() {
        let mut hvcc = vec![0_u8; HEADER_LENGTH];
        hvcc[0] = 1;
        hvcc[21] = 0xFF;
        hvcc[22] = 2;
        hvcc.extend([0xA0, 0, 1, 0, 2, 0x40, 1]);
        hvcc.extend([0xA1, 0, 2, 0, 2, 0x42, 1, 0, 9]);
        let config = HevcConfig::parse(&hvcc);
        assert_eq!(config.nal_length_size, 4);
        assert_eq!(config.nal_units, [vec![0x40, 1], vec![0x42, 1]]);
        let annex_b = HevcConfig::parse(&[0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 1]);
        assert_eq!(annex_b.nal_length_size, 0);
        assert_eq!(annex_b.nal_units.len(), 2);
    }
}
