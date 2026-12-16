//! The HDR metadata OBUs of AV1 (`metadata_hdr_cll`,
//! `metadata_hdr_mdcv`, 5.8.3 and 5.8.4), read into `HdrMetadata` in the
//! units HEVC's SEI messages use.

use crate::hdr_metadata::Chromaticity;
use crate::hdr_metadata::ContentLight;
use crate::hdr_metadata::HdrMetadata;
use crate::hdr_metadata::MasteringDisplay;

/// `METADATA_TYPE_HDR_CLL`.
const CONTENT_LIGHT: u8 = 1;
/// `METADATA_TYPE_HDR_MDCV`.
const MASTERING_DISPLAY: u8 = 2;
/// The bytes of a content light payload.
const CONTENT_LIGHT_LENGTH: usize = 4;
/// The bytes of a mastering display payload.
const MASTERING_DISPLAY_LENGTH: usize = 24;

/// Reads a metadata OBU's `payload` into `hdr` if it is HDR metadata;
/// other metadata and short payloads are ignored.
pub(crate) fn read(payload: &[u8], hdr: &mut HdrMetadata) {
    // `metadata_type` is leb128; the HDR types fit its first byte.
    let Some((&kind, rest)) = payload.split_first() else {
        return;
    };
    match kind {
        CONTENT_LIGHT if rest.len() >= CONTENT_LIGHT_LENGTH => {
            hdr.content_light = Some(ContentLight {
                max_content: be_u16(rest, 0),
                max_frame_average: be_u16(rest, 2),
            });
        }
        MASTERING_DISPLAY if rest.len() >= MASTERING_DISPLAY_LENGTH => {
            // Primaries red, green, blue, then the white point, in 0.16
            // fixed point: to 0.00002 steps.
            let chromaticity = |offset: usize| Chromaticity {
                x: fixed_16_to_steps(be_u16(rest, offset)),
                y: fixed_16_to_steps(be_u16(rest, offset + 2)),
            };
            hdr.mastering_display = Some(MasteringDisplay {
                red: chromaticity(0),
                green: chromaticity(4),
                blue: chromaticity(8),
                white: chromaticity(12),
                // 24.8 and 18.14 fixed point cd/m²: to 0.0001 cd/m².
                max_luminance: scale(be_u32(rest, 16), 10_000, 1 << 8),
                min_luminance: scale(be_u32(rest, 20), 10_000, 1 << 14),
            });
        }
        _ => {}
    }
}

fn fixed_16_to_steps(value: u16) -> u16 {
    u16::try_from(scale(u32::from(value), 50_000, 1 << 16)).unwrap_or(u16::MAX)
}

/// `value * numerator / denominator`, rounded to nearest.
fn scale(value: u32, numerator: u64, denominator: u64) -> u32 {
    let scaled = (u64::from(value) * numerator + denominator / 2) / denominator;
    u32::try_from(scaled).unwrap_or(u32::MAX)
}

fn be_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn be_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::read;
    use crate::hdr_metadata::HdrMetadata;

    #[test]
    fn content_light_is_read() {
        let mut hdr = HdrMetadata::default();
        read(&[1, 0x03, 0xE8, 0x01, 0x90], &mut hdr);
        let light = hdr.content_light.expect("content light");
        assert_eq!(
            (light.max_content, light.max_frame_average),
            (1000, 400),
            "MaxCLL, MaxFALL"
        );
    }

    #[test]
    fn mastering_display_is_converted() {
        // BT.2020 red (0.708, 0.292) and a D65 white (0.3127, 0.329),
        // 1000 and 0.005 cd/m².
        let fixed = |value: f64| {
            let fixed = (value * 65_536.0).round();
            u16::try_from(fixed as i64).expect("in range").to_be_bytes()
        };
        let mut payload = vec![2];
        for value in [0.708, 0.292, 0.17, 0.797, 0.131, 0.046, 0.3127, 0.329] {
            payload.extend_from_slice(&fixed(value));
        }
        payload.extend_from_slice(&(1000_u32 << 8).to_be_bytes());
        payload.extend_from_slice(&82_u32.to_be_bytes()); // 0.005 * 16384
        let mut hdr = HdrMetadata::default();
        read(&payload, &mut hdr);
        let display = hdr.mastering_display.expect("a mastering display");
        assert_eq!((display.red.x, display.red.y), (35_400, 14_600), "red");
        assert_eq!(
            (display.white.x, display.white.y),
            (15_635, 16_450),
            "white"
        );
        assert_eq!(display.max_luminance, 10_000_000, "peak");
        assert_eq!(display.min_luminance, 50, "black");
    }

    #[test]
    fn other_metadata_is_ignored() {
        let mut hdr = HdrMetadata::default();
        read(&[4, 1, 2, 3, 4, 5], &mut hdr);
        read(&[1, 0], &mut hdr);
        assert_eq!(hdr, HdrMetadata::default(), "nothing read");
    }
}
