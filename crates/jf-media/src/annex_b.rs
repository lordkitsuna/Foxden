//! `AnnexB`: H.264 and HEVC samples (length-prefixed NAL units) as the
//! start-code byte stream MPEG-TS carries, with an access unit delimiter
//! first and the parameter sets before each keyframe (what ffmpeg's
//! `h264_mp4toannexb`/`hevc_mp4toannexb` and the TS muxer do).

/// A start code.
const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// H.264 access unit delimiter (any slice type).
const H264_DELIMITER: [u8; 2] = [0x09, 0xF0];
/// HEVC access unit delimiter (type 35, any picture type).
const HEVC_DELIMITER: [u8; 3] = [0x46, 0x01, 0x50];

/// The codec of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NalCodec {
    H264,
    Hevc,
}

/// How to turn a stream's samples into Annex B.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnexB {
    pub codec: NalCodec,
    /// Bytes of each NAL unit's length prefix.
    pub length_size: usize,
    /// SPS and PPS (and VPS first for HEVC), as stored.
    pub parameter_sets: Vec<Vec<u8>>,
}

impl AnnexB {
    /// From an `avcC` payload (AVCDecoderConfigurationRecord).
    #[must_use]
    pub fn from_avcc(record: &[u8]) -> Option<Self> {
        let length_size = usize::from(record.get(4)? & 3) + 1;
        let mut position = 5;
        let mut parameter_sets = Vec::new();
        for mask in [0x1F, 0xFF] {
            let count = usize::from(record.get(position)? & mask);
            position += 1;
            for _ in 0..count {
                let (unit, next) = length_prefixed(record, position)?;
                parameter_sets.push(unit.to_vec());
                position = next;
            }
        }
        Some(Self {
            codec: NalCodec::H264,
            length_size,
            parameter_sets,
        })
    }

    /// From an `hvcC` payload (HEVCDecoderConfigurationRecord).
    #[must_use]
    pub fn from_hvcc(record: &[u8]) -> Option<Self> {
        let length_size = usize::from(record.get(21)? & 3) + 1;
        let arrays = usize::from(*record.get(22)?);
        let mut position = 23;
        let mut parameter_sets = Vec::new();
        for _ in 0..arrays {
            let kind = record.get(position)? & 0x3F;
            let count = usize::from(u16::from_be_bytes([
                *record.get(position + 1)?,
                *record.get(position + 2)?,
            ]));
            position += 3;
            for _ in 0..count {
                let (unit, next) = length_prefixed(record, position)?;
                if matches!(kind, 32..=34) {
                    parameter_sets.push(unit.to_vec());
                }
                position = next;
            }
        }
        Some(Self {
            codec: NalCodec::Hevc,
            length_size,
            parameter_sets,
        })
    }

    /// The sample as Annex B; `None` when its length prefixes do not add
    /// up.
    #[must_use]
    pub fn convert(&self, sample: &[u8], keyframe: bool) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(sample.len() + 64);
        out.extend_from_slice(&START_CODE);
        match self.codec {
            NalCodec::H264 => out.extend_from_slice(&H264_DELIMITER),
            NalCodec::Hevc => out.extend_from_slice(&HEVC_DELIMITER),
        }
        if keyframe {
            for unit in &self.parameter_sets {
                out.extend_from_slice(&START_CODE);
                out.extend_from_slice(unit);
            }
        }
        let mut position = 0;
        while position < sample.len() {
            let prefix = sample.get(position..position + self.length_size)?;
            let mut length = 0_usize;
            for byte in prefix {
                length = (length << 8) | usize::from(*byte);
            }
            position += self.length_size;
            let unit = sample.get(position..position + length)?;
            position += length;
            if !self.is_delimiter(unit) {
                out.extend_from_slice(&START_CODE);
                out.extend_from_slice(unit);
            }
        }
        Some(out)
    }

    /// A delimiter already in the sample (one is written first instead).
    fn is_delimiter(&self, unit: &[u8]) -> bool {
        match self.codec {
            NalCodec::H264 => unit.first().is_some_and(|byte| byte & 0x1F == 9),
            NalCodec::Hevc => unit.first().is_some_and(|byte| (byte >> 1) & 0x3F == 35),
        }
    }
}

/// A unit with a 16-bit length at `position`, and where the next starts.
fn length_prefixed(data: &[u8], position: usize) -> Option<(&[u8], usize)> {
    let length = usize::from(u16::from_be_bytes([
        *data.get(position)?,
        *data.get(position + 1)?,
    ]));
    let unit = data.get(position + 2..position + 2 + length)?;
    Some((unit, position + 2 + length))
}

#[cfg(test)]
mod tests {
    use super::AnnexB;

    #[test]
    fn keyframes_get_parameter_sets_after_the_delimiter() {
        // avcC: version 1, profile 100, compat 0, level 10, 4-byte lengths,
        // one SPS (67 01), one PPS (68 02).
        let record = [1, 100, 0, 10, 0xFF, 0xE1, 0, 2, 0x67, 1, 1, 0, 2, 0x68, 2];
        let annex = AnnexB::from_avcc(&record).expect("avcC");
        let sample = [0, 0, 0, 2, 0x65, 0xAA, 0, 0, 0, 2, 0x09, 0xF0];
        let converted = annex.convert(&sample, true).expect("converted");
        assert_eq!(
            converted,
            [
                0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65,
                0xAA
            ]
        );
        assert_eq!(
            annex.convert(&[0, 0, 0, 9, 1], false),
            None,
            "a length past the end"
        );
    }
}
