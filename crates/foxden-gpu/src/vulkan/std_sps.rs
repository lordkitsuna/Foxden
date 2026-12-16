//! `StdSps`: an H.264 SPS as Vulkan Video wants it.

use cros_codecs::codec::h264::parser::Sps;
use vulkanalia::vk::video;

use crate::vulkan::std_level;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// Every scaling list (six 4x4, six 8x8) given explicitly.
const ALL_LISTS: u16 = 0b1111_1111_1111;

/// `StdVideoH264SequenceParameterSet` with the arrays it points to, which
/// are boxed so the pointers survive a move.
pub(crate) struct StdSps {
    sps: video::StdVideoH264SequenceParameterSet,
    _scaling_lists: Box<video::StdVideoH264ScalingLists>,
    _offsets: Box<[i32; 255]>,
}

impl StdSps {
    pub(crate) fn new(sps: &Sps) -> Self {
        let mut flags = video::StdVideoH264SpsFlags::zeroed();
        flags.set_constraint_set0_flag(sps.constraint_set0_flag.into());
        flags.set_constraint_set1_flag(sps.constraint_set1_flag.into());
        flags.set_constraint_set2_flag(sps.constraint_set2_flag.into());
        flags.set_constraint_set3_flag(sps.constraint_set3_flag.into());
        flags.set_constraint_set4_flag(sps.constraint_set4_flag.into());
        flags.set_constraint_set5_flag(sps.constraint_set5_flag.into());
        flags.set_direct_8x8_inference_flag(sps.direct_8x8_inference_flag.into());
        flags.set_mb_adaptive_frame_field_flag(sps.mb_adaptive_frame_field_flag.into());
        flags.set_frame_mbs_only_flag(sps.frame_mbs_only_flag.into());
        flags.set_delta_pic_order_always_zero_flag(sps.delta_pic_order_always_zero_flag.into());
        flags.set_separate_colour_plane_flag(sps.separate_colour_plane_flag.into());
        flags.set_gaps_in_frame_num_value_allowed_flag(
            sps.gaps_in_frame_num_value_allowed_flag.into(),
        );
        flags.set_qpprime_y_zero_transform_bypass_flag(
            sps.qpprime_y_zero_transform_bypass_flag.into(),
        );
        flags.set_frame_cropping_flag(sps.frame_cropping_flag.into());
        flags.set_seq_scaling_matrix_present_flag(sps.seq_scaling_matrix_present_flag.into());
        // Decoding needs nothing from the VUI.
        flags.set_vui_parameters_present_flag(0);

        let scaling_lists = Box::new(scaling_lists(
            sps.seq_scaling_matrix_present_flag,
            &sps.scaling_lists_4x4,
            &sps.scaling_lists_8x8,
        ));
        let offsets = Box::new(sps.offset_for_ref_frame);

        let mut std = video::StdVideoH264SequenceParameterSet::zeroed();
        std.flags = flags;
        std.profile_idc = video::StdVideoH264ProfileIdc(i32::from(sps.profile_idc));
        std.level_idc = std_level::h264_idc(sps.level_idc as u8);
        std.chroma_format_idc =
            video::StdVideoH264ChromaFormatIdc(i32::from(sps.chroma_format_idc));
        std.seq_parameter_set_id = sps.seq_parameter_set_id;
        std.bit_depth_luma_minus8 = sps.bit_depth_luma_minus8;
        std.bit_depth_chroma_minus8 = sps.bit_depth_chroma_minus8;
        std.log2_max_frame_num_minus4 = sps.log2_max_frame_num_minus4;
        std.pic_order_cnt_type = video::StdVideoH264PocType(i32::from(sps.pic_order_cnt_type));
        std.offset_for_non_ref_pic = sps.offset_for_non_ref_pic;
        std.offset_for_top_to_bottom_field = sps.offset_for_top_to_bottom_field;
        std.log2_max_pic_order_cnt_lsb_minus4 = sps.log2_max_pic_order_cnt_lsb_minus4;
        std.num_ref_frames_in_pic_order_cnt_cycle = sps.num_ref_frames_in_pic_order_cnt_cycle;
        std.max_num_ref_frames = sps.max_num_ref_frames;
        std.pic_width_in_mbs_minus1 = u32::from(sps.pic_width_in_mbs_minus1);
        std.pic_height_in_map_units_minus1 = u32::from(sps.pic_height_in_map_units_minus1);
        std.frame_crop_left_offset = sps.frame_crop_left_offset;
        std.frame_crop_right_offset = sps.frame_crop_right_offset;
        std.frame_crop_top_offset = sps.frame_crop_top_offset;
        std.frame_crop_bottom_offset = sps.frame_crop_bottom_offset;
        std.pOffsetForRefFrame = offsets.as_ptr();
        std.pScalingLists = if sps.seq_scaling_matrix_present_flag {
            &raw const *scaling_lists
        } else {
            std::ptr::null()
        };
        Self {
            sps: std,
            _scaling_lists: scaling_lists,
            _offsets: offsets,
        }
    }

    /// The structure; its pointers are valid while `self` lives.
    pub(crate) fn std(&self) -> &video::StdVideoH264SequenceParameterSet {
        &self.sps
    }
}

/// Scaling lists in the bitstream's (zigzag) order, as the parser leaves
/// them, every list given explicitly: the parser has already applied the
/// fall-back rules.
pub(crate) fn scaling_lists(
    present: bool,
    lists_4x4: &[[u8; 16]; 6],
    lists_8x8: &[[u8; 64]; 6],
) -> video::StdVideoH264ScalingLists {
    let mut lists = video::StdVideoH264ScalingLists::zeroed();
    if present {
        lists.scaling_list_present_mask = ALL_LISTS;
        lists.use_default_scaling_matrix_mask = 0;
        lists.ScalingList4x4 = *lists_4x4;
        lists.ScalingList8x8 = *lists_8x8;
    }
    lists
}
