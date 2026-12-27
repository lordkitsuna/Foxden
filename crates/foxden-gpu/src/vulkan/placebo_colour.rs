//! H.273 colour code points as libplacebo's colour enums.

use foxden_placebo_sys::ffi;

use crate::hdr_metadata::Chromaticity;
use crate::hdr_metadata::HdrMetadata;
use crate::picture_colour::PictureColour;
use crate::video_colour::VideoColour;
use crate::vulkan::picture_format::PictureFormat;

/// The matrix and range; the bit encoding of `format`
/// (NV12 8-bit, P010 10 bits in 16). An unknown matrix is BT.601,
/// as swscale (and so ffmpeg's `overlay`) takes it at any size.
pub(crate) fn repr(colour: VideoColour, format: PictureFormat) -> ffi::pl_color_repr {
    let sys = match colour.matrix.0 {
        1 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_709,
        5 | 6 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_601,
        7 => ffi::pl_color_system::PL_COLOR_SYSTEM_SMPTE_240M,
        9 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_2020_NC,
        // Unspecified (or unknown) as swscale takes it: libplacebo would
        // leave an unknown system unconverted, drawing overlays' RGB
        // into the YCbCr planes as it is.
        _ => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_601,
    };
    let levels = if colour.full_range {
        ffi::pl_color_levels::PL_COLOR_LEVELS_FULL
    } else {
        ffi::pl_color_levels::PL_COLOR_LEVELS_LIMITED
    };
    ffi::pl_color_repr {
        sys,
        levels,
        bits: match format {
            PictureFormat::Nv12 => ffi::pl_bit_encoding {
                sample_depth: 8,
                color_depth: 8,
                bit_shift: 0,
            },
            // Ten bits in the high bits of sixteen.
            PictureFormat::P010 => ffi::pl_bit_encoding {
                sample_depth: 16,
                color_depth: 10,
                bit_shift: 6,
            },
        },
        ..Default::default()
    }
}

/// The primaries, transfer and HDR metadata, each H.273 code as
/// libplacebo's own libav mapping takes it (`pl_primaries_from_av`,
/// `pl_transfer_from_av`); unspecified and unknown ones are guessed by
/// libplacebo.
pub(crate) fn space(picture: &PictureColour) -> ffi::pl_color_space {
    let colour = picture.description;
    let primaries = match colour.primaries.0 {
        1 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_709,
        4 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_470M,
        5 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_601_625,
        6 | 7 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_601_525,
        8 => ffi::pl_color_primaries::PL_COLOR_PRIM_FILM_C,
        9 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_2020,
        10 => ffi::pl_color_primaries::PL_COLOR_PRIM_CIE_1931,
        11 => ffi::pl_color_primaries::PL_COLOR_PRIM_DCI_P3,
        12 => ffi::pl_color_primaries::PL_COLOR_PRIM_DISPLAY_P3,
        22 => ffi::pl_color_primaries::PL_COLOR_PRIM_EBU_3213,
        _ => ffi::pl_color_primaries::PL_COLOR_PRIM_UNKNOWN,
    };
    let transfer = match colour.transfer.0 {
        1 | 6 | 7 | 11 | 12 | 14 | 15 => ffi::pl_color_transfer::PL_COLOR_TRC_BT_1886,
        4 => ffi::pl_color_transfer::PL_COLOR_TRC_GAMMA22,
        5 => ffi::pl_color_transfer::PL_COLOR_TRC_GAMMA28,
        8 => ffi::pl_color_transfer::PL_COLOR_TRC_LINEAR,
        13 => ffi::pl_color_transfer::PL_COLOR_TRC_SRGB,
        16 => ffi::pl_color_transfer::PL_COLOR_TRC_PQ,
        17 => ffi::pl_color_transfer::PL_COLOR_TRC_ST428,
        18 => ffi::pl_color_transfer::PL_COLOR_TRC_HLG,
        _ => ffi::pl_color_transfer::PL_COLOR_TRC_UNKNOWN,
    };
    ffi::pl_color_space {
        primaries,
        transfer,
        hdr: hdr_metadata(&picture.hdr),
    }
}

/// HDR10 metadata in libplacebo's units (CIE xy, cd/m²); zero where the
/// stream is silent, which libplacebo infers.
fn hdr_metadata(hdr: &HdrMetadata) -> ffi::pl_hdr_metadata {
    let mut metadata = ffi::pl_hdr_metadata::default();
    if let Some(display) = hdr.mastering_display {
        let xy = |point: Chromaticity| ffi::pl_cie_xy {
            x: f32::from(point.x) * 0.000_02,
            y: f32::from(point.y) * 0.000_02,
        };
        metadata.prim = ffi::pl_raw_primaries {
            red: xy(display.red),
            green: xy(display.green),
            blue: xy(display.blue),
            white: xy(display.white),
        };
        metadata.max_luma = luminance(display.max_luminance);
        metadata.min_luma = luminance(display.min_luminance);
    }
    if let Some(light) = hdr.content_light {
        metadata.max_cll = f32::from(light.max_content);
        metadata.max_fall = f32::from(light.max_frame_average);
    }
    metadata
}

/// A luminance in 0.0001 cd/m² steps, in cd/m².
fn luminance(steps: u32) -> f32 {
    // Rounding to f32's 24 bits changes the value by under 1e-7 of it,
    // far below a visible change.
    #[expect(clippy::cast_possible_truncation, reason = "see above")]
    let luminance = (f64::from(steps) * 0.0001) as f32;
    luminance
}

#[cfg(test)]
mod tests {
    use foxden_placebo_sys::ffi;

    use super::space;
    use crate::picture_colour::PictureColour;
    use crate::video_colour::ColourPrimaries;
    use crate::video_colour::TransferCharacteristics;
    use crate::video_colour::VideoColour;

    fn colour(primaries: u8, transfer: u8) -> PictureColour {
        PictureColour::without_hdr(VideoColour {
            primaries: ColourPrimaries(primaries),
            transfer: TransferCharacteristics(transfer),
            ..VideoColour::BT709
        })
    }

    #[test]
    fn wide_gamut_primaries_are_named_not_guessed() {
        // PQ in Display P3 tone mapped to BT.709: guessed primaries
        // (BT.709) would skip the gamut mapping.
        let display_p3 = space(&colour(12, 16));
        assert_eq!(
            display_p3.primaries,
            ffi::pl_color_primaries::PL_COLOR_PRIM_DISPLAY_P3
        );
        assert_eq!(display_p3.transfer, ffi::pl_color_transfer::PL_COLOR_TRC_PQ);
        let cases = [
            (8, ffi::pl_color_primaries::PL_COLOR_PRIM_FILM_C),
            (10, ffi::pl_color_primaries::PL_COLOR_PRIM_CIE_1931),
            (11, ffi::pl_color_primaries::PL_COLOR_PRIM_DCI_P3),
            (22, ffi::pl_color_primaries::PL_COLOR_PRIM_EBU_3213),
            (2, ffi::pl_color_primaries::PL_COLOR_PRIM_UNKNOWN),
        ];
        for (code, expected) in cases {
            assert_eq!(
                space(&colour(code, 1)).primaries,
                expected,
                "primaries {code}"
            );
        }
    }

    #[test]
    fn transfers_follow_libplacebos_libav_mapping() {
        let cases = [
            (4, ffi::pl_color_transfer::PL_COLOR_TRC_GAMMA22),
            (5, ffi::pl_color_transfer::PL_COLOR_TRC_GAMMA28),
            (7, ffi::pl_color_transfer::PL_COLOR_TRC_BT_1886),
            (8, ffi::pl_color_transfer::PL_COLOR_TRC_LINEAR),
            (17, ffi::pl_color_transfer::PL_COLOR_TRC_ST428),
            (2, ffi::pl_color_transfer::PL_COLOR_TRC_UNKNOWN),
        ];
        for (code, expected) in cases {
            assert_eq!(
                space(&colour(1, code)).transfer,
                expected,
                "transfer {code}"
            );
        }
    }
}
