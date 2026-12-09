//! HEVC from an encoder (Annex B) in MP4's form: the `hvcC` record of
//! its parameter sets and length-prefixed samples.

use crate::encoded_h264;

/// `nal_unit_type` of a video parameter set.
const VPS: u8 = 32;
/// `nal_unit_type` of a sequence parameter set.
const SPS: u8 = 33;
/// `nal_unit_type` of a picture parameter set.
const PPS: u8 = 34;
/// `nal_unit_type` of an access unit delimiter.
const DELIMITER: u8 = 35;

/// The SPS bytes (after emulation prevention is undone) up to the end of
/// the general profile, tier and level: the two header bytes, a byte of
/// ids, then twelve.
const SPS_PROFILE_END: usize = 15;

fn unit_type(unit: &[u8]) -> u8 {
    (unit[0] >> 1) & 0x3F
}

/// The first `length` bytes of `unit`'s payload with emulation
/// prevention bytes (the 3 of `00 00 03`) removed; `None` if shorter.
fn unescaped_prefix(unit: &[u8], length: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(length);
    let mut zeros = 0;
    for byte in unit {
        if bytes.len() == length {
            break;
        }
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        bytes.push(*byte);
    }
    (bytes.len() == length).then_some(bytes)
}

/// The `hvcC` record (ISO/IEC 14496-15 8.3.3.1) for the first VPS, SPS
/// and PPS of `header`, with 4-byte lengths; `None` without all three.
/// The SPS gives the profile, tier and level; the rest is what our
/// encoder writes (4:2:0, 8-bit, no reordering, sub-layers nested).
#[must_use]
pub fn hvc_config(header: &[u8]) -> Option<Vec<u8>> {
    let units = encoded_h264::nal_units(header);
    let find = |kind: u8| {
        units
            .iter()
            .find(|unit| unit.len() > 2 && unit_type(unit) == kind)
            .copied()
    };
    let (vps, sps, pps) = (find(VPS)?, find(SPS)?, find(PPS)?);
    let start = unescaped_prefix(sps, SPS_PROFILE_END)?;
    let sub_layers = ((start[2] >> 1) & 7) + 1;
    let nested = start[2] & 1;
    let mut record = vec![1];
    // Profile space, tier, profile, compatibility and constraint flags,
    // level: as the SPS has them.
    record.extend_from_slice(&start[3..SPS_PROFILE_END]);
    record.extend_from_slice(&[
        // No minimum spatial segmentation.
        0xF0,
        0x00,
        // Parallelism unknown.
        0xFC,
        // 4:2:0.
        0xFC | 1,
        // 8-bit luma and chroma.
        0xF8,
        0xF8,
        // No average frame rate.
        0,
        0,
        // Frame rate not constant, sub-layers, nesting, 4-byte lengths.
        (sub_layers << 3) | (nested << 2) | 3,
        3,
    ]);
    for unit in [vps, sps, pps] {
        // Complete arrays (the samples carry no parameter sets).
        record.push(0x80 | unit_type(unit));
        record.extend_from_slice(&1_u16.to_be_bytes());
        record.extend_from_slice(&u16::try_from(unit.len()).ok()?.to_be_bytes());
        record.extend_from_slice(unit);
    }
    Some(record)
}

/// One encoded picture as an MP4 sample: each NAL unit after a 4-byte
/// length, parameter sets and delimiters left out (the `hvcC` holds
/// them).
///
/// # Panics
/// A NAL unit of 4 GiB or more.
#[must_use]
pub fn length_prefixed(annex_b: &[u8]) -> Vec<u8> {
    let mut sample = Vec::with_capacity(annex_b.len() + 16);
    for unit in encoded_h264::nal_units(annex_b) {
        if unit.len() < 2 || matches!(unit_type(unit), VPS | SPS | PPS | DELIMITER) {
            continue;
        }
        let length = u32::try_from(unit.len()).expect("a NAL unit below 4 GiB");
        sample.extend_from_slice(&length.to_be_bytes());
        sample.extend_from_slice(unit);
    }
    sample
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VPS, an SPS (Main, level 4, its zero constraint flags escaped)
    /// and a PPS, as an encoder writes them.
    const HEADER: [u8; 42] = [
        0, 0, 0, 1, 0x40, 0x01, 0x0C, 0x01, // VPS (shortened)
        0, 0, 0, 1, 0x42, 0x01, // SPS header
        0x01, // ids: one sub-layer, nested
        0x01, 0x60, 0, 0, 3, 0, // Main, compatible with Main and Main 10, escaped
        0x90, 0, 0, 3, 0, 0, 3, 0,    // constraint flags, two escapes
        120,  // level 4
        0xA0, // more SPS
        0, 0, 1, 0x44, 0x01, 0xC1, // PPS
        0, 0, 1, 0x4E, 0x01, // SEI, not a parameter set
    ];

    #[test]
    fn the_record_holds_the_profile_and_the_parameter_sets() {
        let record = hvc_config(&HEADER).expect("all three sets");
        assert_eq!(
            &record[..23],
            &[
                1, 0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 120, 0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8,
                0, 0, 0x0F, 3
            ],
            "header"
        );
        let vps = [0x40, 0x01, 0x0C, 0x01];
        assert_eq!(&record[23..28], &[0xA0, 0, 1, 0, 4], "VPS array");
        assert_eq!(&record[28..32], &vps);
        assert_eq!(&record[32..37], &[0xA1, 0, 1, 0, 19], "SPS array");
        assert_eq!(record[37..56], HEADER[12..31], "SPS as written");
        assert_eq!(&record[56..61], &[0xA2, 0, 1, 0, 3], "PPS array");
        assert_eq!(record.len(), 64);
        assert_eq!(hvc_config(&HEADER[..8]), None, "no SPS");
    }

    #[test]
    fn samples_keep_pictures_and_drop_parameter_sets() {
        // An access unit delimiter, then the parameter sets and a slice.
        let mut stream = vec![0, 0, 0, 1, 0x46, 0x01, 0x50];
        stream.extend_from_slice(&HEADER);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0xAF]);
        let sample = length_prefixed(&stream);
        assert_eq!(
            sample,
            [0, 0, 0, 2, 0x4E, 0x01, 0, 0, 0, 3, 0x26, 0x01, 0xAF]
        );
    }
}
