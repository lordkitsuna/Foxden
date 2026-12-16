//! H.264 from an encoder (Annex B) in MP4's form: the `avcC` record of
//! its parameter sets and length-prefixed samples.

/// `nal_unit_type` of a sequence parameter set.
const SPS: u8 = 7;
/// `nal_unit_type` of a picture parameter set.
const PPS: u8 = 8;
/// `nal_unit_type` of an access unit delimiter.
const DELIMITER: u8 = 9;

/// The NAL units of an Annex B stream (after 3- or 4-byte start codes),
/// without trailing zero bytes.
#[must_use]
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            starts.push(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (position, start) in starts.iter().enumerate() {
        let end = starts.get(position + 1).map_or(data.len(), |next| next - 3);
        let mut unit = &data[*start..end];
        // The zero before a 4-byte start code belongs to no unit.
        while let [rest @ .., 0] = unit {
            unit = rest;
        }
        if !unit.is_empty() {
            units.push(unit);
        }
    }
    units
}

fn unit_type(unit: &[u8]) -> u8 {
    unit[0] & 0x1F
}

/// The `avcC` record (ISO/IEC 14496-15 5.3.3.1) for the first SPS and
/// PPS of `header`, with 4-byte lengths; `None` without both.
#[must_use]
pub fn avc_config(header: &[u8]) -> Option<Vec<u8>> {
    let units = nal_units(header);
    let sps = *units.iter().find(|unit| unit_type(unit) == SPS)?;
    let pps = *units.iter().find(|unit| unit_type(unit) == PPS)?;
    if sps.len() < 4 {
        return None;
    }
    let profile_idc = sps[1];
    let mut record = vec![1, profile_idc, sps[2], sps[3], 0xFC | 3, 0xE0 | 1];
    record.extend_from_slice(&u16::try_from(sps.len()).ok()?.to_be_bytes());
    record.extend_from_slice(sps);
    record.push(1);
    record.extend_from_slice(&u16::try_from(pps.len()).ok()?.to_be_bytes());
    record.extend_from_slice(pps);
    if matches!(profile_idc, 100 | 110 | 122 | 144) {
        // High profiles: 4:2:0, 8-bit, no SPS extensions (as our
        // encoder writes them).
        record.extend_from_slice(&[0xFC | 1, 0xF8, 0xF8, 0]);
    }
    Some(record)
}

/// One encoded picture as an MP4 sample: each NAL unit after a 4-byte
/// length, parameter sets and delimiters left out (the `avcC` holds
/// them).
///
/// # Panics
/// A NAL unit of 4 GiB or more.
#[must_use]
pub fn length_prefixed(annex_b: &[u8]) -> Vec<u8> {
    let mut sample = Vec::with_capacity(annex_b.len() + 16);
    for unit in nal_units(annex_b) {
        if matches!(unit_type(unit), SPS | PPS | DELIMITER) {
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

    const HEADER: [u8; 17] = [
        0, 0, 0, 1, 0x67, 100, 0, 30, 0xAA, // SPS: High, level 3.0
        0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0x80, // PPS
    ];

    #[test]
    fn units_split_at_three_and_four_byte_start_codes() {
        let data = [
            0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3, 4,
        ];
        let units = nal_units(&data);
        assert_eq!(units, [&[0x67, 1][..], &[0x68, 2], &[0x65, 3, 4]]);
    }

    #[test]
    fn the_record_carries_both_sets_and_the_high_profile_tail() {
        let record = avc_config(&HEADER).expect("a record");
        assert_eq!(&record[..6], &[1, 100, 0, 30, 0xFF, 0xE1]);
        assert_eq!(&record[6..8], &[0, 5], "SPS length");
        assert_eq!(&record[8..13], &[0x67, 100, 0, 30, 0xAA]);
        assert_eq!(&record[13..16], &[1, 0, 4], "one PPS of 4 bytes");
        assert_eq!(&record[16..20], &[0x68, 0xEE, 0x3C, 0x80]);
        assert_eq!(&record[20..], &[0xFD, 0xF8, 0xF8, 0]);
    }

    #[test]
    fn samples_keep_slices_only() {
        let mut picture = HEADER.to_vec();
        picture.extend_from_slice(&[0, 0, 0, 1, 0x65, 9, 8, 7]);
        assert_eq!(length_prefixed(&picture), [0, 0, 0, 4, 0x65, 9, 8, 7]);
    }
}
