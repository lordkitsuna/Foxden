//! AV1 from an encoder (temporal units of the low overhead format) in
//! MP4's form: the `av1C` record and samples without temporal
//! delimiters (AV1 in ISOBMFF 2.3, 2.4).

use foxden_probe::av1::SequenceHeader;
use foxden_probe::av1::obus;

/// `OBU_TEMPORAL_DELIMITER`.
const TEMPORAL_DELIMITER: u8 = 2;

/// `av1C`'s first byte: its marker bit and version 1.
const MARKER_VERSION: u8 = 0x81;

/// The `av1C` record (AV1 in ISOBMFF 2.3.3) of the stream whose
/// sequence header OBU is `sequence_header` (which becomes its
/// configuration OBU); `None` if it holds no sequence header that
/// parses.
#[must_use]
pub fn av1_config(sequence_header: &[u8]) -> Option<Vec<u8>> {
    let header = SequenceHeader::find(sequence_header)?;
    let bit = |flag: bool, shift: u8| u8::from(flag) << shift;
    let mut record = vec![
        MARKER_VERSION,
        (u8::try_from(header.profile).ok()? << 5) | u8::try_from(header.level).ok()?,
        bit(header.high_tier, 7)
            | bit(header.bit_depth > 8, 6)
            | bit(header.bit_depth == 12, 5)
            | bit(header.mono_chrome, 4)
            | bit(header.subsampling_x, 3)
            | bit(header.subsampling_y, 2)
            | u8::try_from(header.chroma_sample_position).ok()?,
        // No initial presentation delay.
        0,
    ];
    record.extend_from_slice(sequence_header);
    Some(record)
}

/// One temporal unit as an MP4 sample: its OBUs without temporal
/// delimiters (a key frame's keeps its sequence header, as sync samples
/// must). A unit whose OBUs do not split is kept whole, for the decoder
/// to report.
#[must_use]
pub fn sample(temporal_unit: &[u8]) -> Vec<u8> {
    let Some(units) = obus::split(temporal_unit) else {
        return temporal_unit.to_vec();
    };
    let mut sample = Vec::with_capacity(temporal_unit.len());
    for unit in units {
        if unit.kind != TEMPORAL_DELIMITER {
            sample.extend_from_slice(unit.whole);
        }
    }
    sample
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sequence header OBU: Main profile at level 8 (4.0), 256x192,
    /// 8-bit 4:2:0 without a colour description, order hints on.
    const SEQUENCE_HEADER: [u8; 13] = [
        0x0A, 0x0B, 0x00, 0x00, 0x00, 0x41, 0xDF, 0xFE, 0xFC, 0x02, 0x1C, 0x00, 0x40,
    ];

    #[test]
    fn samples_drop_temporal_delimiters() {
        let mut data = vec![0x12, 0x00];
        data.extend_from_slice(&SEQUENCE_HEADER);
        data.extend_from_slice(&[0x32, 0x81, 0x01]);
        data.extend_from_slice(&[0xAB; 129]);
        assert_eq!(sample(&data), data[2..]);
        assert_eq!(sample(&data[..20]), data[..20], "a cut unit is kept");
    }

    #[test]
    fn the_record_follows_the_sequence_header() {
        let header = SequenceHeader::find(&SEQUENCE_HEADER).expect("header");
        assert_eq!((header.profile, header.level), (0, 8));
        assert_eq!((header.max_width, header.max_height), (256, 192));
        let record = av1_config(&SEQUENCE_HEADER).expect("record");
        assert_eq!(record[..4], [0x81, 0x08, 0x0C, 0x00]);
        assert_eq!(record[4..], SEQUENCE_HEADER);
        assert_eq!(av1_config(&[0x12, 0x00]), None, "no sequence header");
    }
}
