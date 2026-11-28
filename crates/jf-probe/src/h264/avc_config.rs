//! `AvcConfig`: the codec's extradata, either an `avcC` record or Annex B
//! parameter sets (`ff_h264_decode_extradata`).

use crate::nal_units;

/// Parameter-set NAL units and how samples frame their NAL units.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AvcConfig {
    /// `avcC` (length-prefixed samples) rather than Annex B start codes.
    pub is_avc: bool,
    /// Bytes in each NAL length prefix (0 for Annex B).
    pub nal_length_size: usize,
    /// SPS and PPS NAL units, with their header byte.
    pub nal_units: Vec<Vec<u8>>,
}

impl AvcConfig {
    /// Parses extradata; `None` when it is neither form.
    #[must_use]
    pub fn parse(extradata: &[u8]) -> Option<Self> {
        if extradata.first() == Some(&1) {
            return Self::avcc(extradata);
        }
        let nal_units = nal_units::annex_b(extradata);
        (!nal_units.is_empty()).then_some(Self {
            is_avc: false,
            nal_length_size: 0,
            nal_units: nal_units.into_iter().map(<[u8]>::to_vec).collect(),
        })
    }

    fn avcc(data: &[u8]) -> Option<Self> {
        if data.len() < 7 {
            return None;
        }
        let nal_length_size = usize::from(data[4] & 3) + 1;
        let mut nal_units = Vec::new();
        let mut at = 5;
        for count_mask in [0x1F_u8, 0xFF] {
            let count = *data.get(at)? & count_mask;
            at += 1;
            for _ in 0..count {
                let length = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
                nal_units.push(data.get(at + 2..at + 2 + length)?.to_vec());
                at += 2 + length;
            }
        }
        Some(Self {
            is_avc: true,
            nal_length_size,
            nal_units,
        })
    }

    /// The NAL units of a sample framed as this configuration says.
    #[must_use]
    pub fn sample_units<'data>(&self, sample: &'data [u8]) -> Vec<&'data [u8]> {
        if self.is_avc {
            nal_units::length_prefixed(sample, self.nal_length_size)
        } else {
            nal_units::annex_b(sample)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_and_annex_b() {
        let avcc = [
            1, 0x64, 0, 0x0A, 0xFF, 0xE1, 0, 2, 0x67, 0x64, 1, 0, 1, 0x68,
        ];
        let config = AvcConfig::parse(&avcc).expect("avcC");
        assert_eq!((config.is_avc, config.nal_length_size), (true, 4));
        assert_eq!(config.nal_units, [vec![0x67, 0x64], vec![0x68]]);
        assert_eq!(
            config.sample_units(&[0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 6]),
            [&[0x65, 1][..], &[6]]
        );
        let annex_b =
            AvcConfig::parse(&[0, 0, 0, 1, 0x67, 7, 0, 0, 1, 0x68, 8, 0]).expect("Annex B");
        assert!(!annex_b.is_avc);
        assert_eq!(annex_b.nal_units, [vec![0x67, 7], vec![0x68, 8]]);
    }
}
