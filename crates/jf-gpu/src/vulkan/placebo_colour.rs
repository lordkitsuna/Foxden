//! H.273 colour code points as libplacebo's colour enums.

use jf_placebo_sys::ffi;

use crate::video_colour::VideoColour;
use crate::vulkan::picture_format::PictureFormat;

/// The matrix and range; the bit encoding of `format`
/// (NV12 8-bit, P010 10 bits in 16). An unknown matrix is left
/// for libplacebo to guess from the picture size.
pub(crate) fn repr(colour: VideoColour, format: PictureFormat) -> ffi::pl_color_repr {
    let sys = match colour.matrix.0 {
        1 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_709,
        5 | 6 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_601,
        7 => ffi::pl_color_system::PL_COLOR_SYSTEM_SMPTE_240M,
        9 => ffi::pl_color_system::PL_COLOR_SYSTEM_BT_2020_NC,
        _ => ffi::pl_color_system::PL_COLOR_SYSTEM_UNKNOWN,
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

/// The primaries and transfer; unknown ones are guessed by libplacebo.
pub(crate) fn space(colour: VideoColour) -> ffi::pl_color_space {
    let primaries = match colour.primaries.0 {
        1 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_709,
        4 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_470M,
        5 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_601_625,
        6 | 7 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_601_525,
        9 => ffi::pl_color_primaries::PL_COLOR_PRIM_BT_2020,
        _ => ffi::pl_color_primaries::PL_COLOR_PRIM_UNKNOWN,
    };
    let transfer = match colour.transfer.0 {
        1 | 6 | 14 | 15 => ffi::pl_color_transfer::PL_COLOR_TRC_BT_1886,
        13 => ffi::pl_color_transfer::PL_COLOR_TRC_SRGB,
        16 => ffi::pl_color_transfer::PL_COLOR_TRC_PQ,
        18 => ffi::pl_color_transfer::PL_COLOR_TRC_HLG,
        _ => ffi::pl_color_transfer::PL_COLOR_TRC_UNKNOWN,
    };
    ffi::pl_color_space {
        primaries,
        transfer,
        ..Default::default()
    }
}
