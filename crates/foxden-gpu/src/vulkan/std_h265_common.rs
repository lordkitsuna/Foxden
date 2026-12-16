//! Pieces the HEVC std parameter sets share: profile, tier and level,
//! picture buffering, scaling lists.

use cros_codecs::codec::h265::parser::ProfileTierLevel;
use cros_codecs::codec::h265::parser::ScalingLists;
use vulkanalia::vk::video;

use crate::vulkan::std_level;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// Table 7-6, intra matrices (`matrixId` 0 to 2), in coded order.
const DEFAULT_INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20,
    21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31,
    29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];

/// Table 7-6, inter matrices (`matrixId` 3 to 5), in coded order.
const DEFAULT_INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20,
    20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28,
    28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

pub(crate) fn profile_tier_level(
    tier_level: &ProfileTierLevel,
) -> video::StdVideoH265ProfileTierLevel {
    let mut flags = video::StdVideoH265ProfileTierLevelFlags::zeroed();
    flags.set_general_tier_flag(tier_level.general_tier_flag.into());
    flags.set_general_progressive_source_flag(tier_level.general_progressive_source_flag.into());
    flags.set_general_interlaced_source_flag(tier_level.general_interlaced_source_flag.into());
    flags.set_general_non_packed_constraint_flag(
        tier_level.general_non_packed_constraint_flag.into(),
    );
    flags.set_general_frame_only_constraint_flag(
        tier_level.general_frame_only_constraint_flag.into(),
    );
    let mut std = video::StdVideoH265ProfileTierLevel::zeroed();
    std.flags = flags;
    std.general_profile_idc =
        video::StdVideoH265ProfileIdc(i32::from(tier_level.general_profile_idc));
    std.general_level_idc = std_level::hevc_idc(tier_level.general_level_idc as u8);
    std
}

/// Picture buffering per sub-layer.
pub(crate) struct Buffering<'arrays, T> {
    pub(crate) max_dec_pic_buffering_minus1: &'arrays [T; 7],
    pub(crate) max_num_reorder_pics: &'arrays [T; 7],
    pub(crate) max_latency_increase_plus1: &'arrays [T; 7],
}

pub(crate) fn picture_buffering<T>(buffering: &Buffering<'_, T>) -> video::StdVideoH265DecPicBufMgr
where
    T: Copy + Into<u32>,
{
    let mut std = video::StdVideoH265DecPicBufMgr::zeroed();
    for layer in 0..7 {
        let narrow = |value: T| u8::try_from(value.into()).unwrap_or(u8::MAX);
        std.max_dec_pic_buffering_minus1[layer] =
            narrow(buffering.max_dec_pic_buffering_minus1[layer]);
        std.max_num_reorder_pics[layer] = narrow(buffering.max_num_reorder_pics[layer]);
        std.max_latency_increase_plus1[layer] = buffering.max_latency_increase_plus1[layer].into();
    }
    std
}

/// The lists as the parser leaves them (coded order; the 32x32 lists at
/// `matrixId` 0 and 3), DC coefficients as values.
pub(crate) fn scaling_lists(lists: &ScalingLists) -> video::StdVideoH265ScalingLists {
    let mut std = video::StdVideoH265ScalingLists::zeroed();
    std.ScalingList4x4 = lists.scaling_list_4x4;
    std.ScalingList8x8 = lists.scaling_list_8x8;
    std.ScalingList16x16 = lists.scaling_list_16x16;
    std.ScalingList32x32 = [lists.scaling_list_32x32[0], lists.scaling_list_32x32[3]];
    let value = |minus8: i16| u8::try_from(minus8 + 8).unwrap_or(16);
    for matrix in 0..6 {
        std.ScalingListDCCoef16x16[matrix] = value(lists.scaling_list_dc_coef_minus8_16x16[matrix]);
    }
    std.ScalingListDCCoef32x32 = [
        value(lists.scaling_list_dc_coef_minus8_32x32[0]),
        value(lists.scaling_list_dc_coef_minus8_32x32[3]),
    ];
    std
}

/// The default lists (7.4.5), used when scaling lists are on but the SPS
/// gives none.
pub(crate) fn default_scaling_lists() -> video::StdVideoH265ScalingLists {
    let mut std = video::StdVideoH265ScalingLists::zeroed();
    std.ScalingList4x4 = [[16; 16]; 6];
    let lists = [
        DEFAULT_INTRA,
        DEFAULT_INTRA,
        DEFAULT_INTRA,
        DEFAULT_INTER,
        DEFAULT_INTER,
        DEFAULT_INTER,
    ];
    std.ScalingList8x8 = lists;
    std.ScalingList16x16 = lists;
    std.ScalingList32x32 = [DEFAULT_INTRA, DEFAULT_INTER];
    std.ScalingListDCCoef16x16 = [16; 6];
    std.ScalingListDCCoef32x32 = [16; 2];
    std
}
