//! `video_params`: an AV1 stream's codec fields. libdav1d exports them
//! from the `av1C` sequence header when it opens (`libdav1d_init_params`,
//! with the maximum frame size); the AV1 parser then sets the same
//! profile, level and colour from it.

use crate::av1::sequence_header::SequenceHeader;
use crate::video_params::Colour;
use crate::video_params::VideoParams;

/// `av1C` bytes before the config OBUs.
const CONFIG_HEADER_LENGTH: usize = 4;

/// The fields for a stream with `extradata` (`av1C`, or bare OBUs); the
/// first sample's sequence header stands in when the extradata has none.
#[must_use]
pub fn video_params(extradata: &[u8], first_sample: Option<&[u8]>) -> Option<VideoParams> {
    let obus = match extradata.first() {
        // An av1C record: marker bit and version 1.
        Some(&first) if first & 0x80 != 0 => {
            if first & 0x7F == 1 && extradata.len() >= CONFIG_HEADER_LENGTH {
                &extradata[CONFIG_HEADER_LENGTH..]
            } else {
                &[]
            }
        }
        _ => extradata,
    };
    let header = SequenceHeader::find(obus).or_else(|| SequenceHeader::find(first_sample?))?;
    Some(VideoParams {
        profile: Some(profile_name(header.profile)),
        level: i32::try_from(header.level).ok(),
        pix_fmt: Some(pixel_format(&header)),
        refs: Some(1),
        colour: Colour {
            range: Some(if header.full_range { 2 } else { 1 }),
            primaries: Some(header.primaries),
            transfer: Some(header.transfer),
            matrix: Some(header.matrix),
        },
        size: Some((header.max_width, header.max_height)),
        ..VideoParams::default()
    })
}

/// `ff_av1_profiles`, or the number.
fn profile_name(profile: u32) -> String {
    match profile {
        0 => "Main".to_owned(),
        1 => "High".to_owned(),
        2 => "Professional".to_owned(),
        other => other.to_string(),
    }
}

/// libdav1d's formats by layout and depth; RGB for sRGB 4:4:4.
fn pixel_format(header: &SequenceHeader) -> String {
    let depth = match header.bit_depth {
        8 => String::new(),
        depth => format!("{depth}le"),
    };
    let base = if header.mono_chrome {
        return if depth.is_empty() {
            "gray".to_owned()
        } else {
            format!("gray{depth}")
        };
    } else {
        match (header.subsampling_x, header.subsampling_y) {
            (true, true) => "yuv420p",
            (true, false) => "yuv422p",
            _ if header.is_srgb() => "gbrp",
            _ => "yuv444p",
        }
    };
    format!("{base}{depth}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_layout_and_depth() {
        let mut header = SequenceHeader {
            bit_depth: 10,
            subsampling_x: true,
            subsampling_y: true,
            ..SequenceHeader::default()
        };
        assert_eq!(pixel_format(&header), "yuv420p10le");
        header.mono_chrome = true;
        assert_eq!(pixel_format(&header), "gray10le");
        header = SequenceHeader {
            bit_depth: 8,
            primaries: 1,
            transfer: 13,
            matrix: 0,
            ..SequenceHeader::default()
        };
        assert_eq!(pixel_format(&header), "gbrp");
        assert_eq!(profile_name(2), "Professional");
    }
}
