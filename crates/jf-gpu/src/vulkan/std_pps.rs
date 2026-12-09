//! `StdPps`: an H.264 PPS as Vulkan Video wants it.

use cros_codecs::codec::h264::parser::Pps;
use vulkanalia::vk::video;

use crate::vulkan::std_sps;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `StdVideoH264PictureParameterSet` with its boxed scaling lists.
pub(crate) struct StdPps {
    pps: video::StdVideoH264PictureParameterSet,
    _scaling_lists: Box<video::StdVideoH264ScalingLists>,
}

impl StdPps {
    pub(crate) fn new(pps: &Pps) -> Self {
        let mut flags = video::StdVideoH264PpsFlags::zeroed();
        flags.set_transform_8x8_mode_flag(pps.transform_8x8_mode_flag.into());
        flags.set_redundant_pic_cnt_present_flag(pps.redundant_pic_cnt_present_flag.into());
        flags.set_constrained_intra_pred_flag(pps.constrained_intra_pred_flag.into());
        flags.set_deblocking_filter_control_present_flag(
            pps.deblocking_filter_control_present_flag.into(),
        );
        flags.set_weighted_pred_flag(pps.weighted_pred_flag.into());
        flags.set_bottom_field_pic_order_in_frame_present_flag(
            pps.bottom_field_pic_order_in_frame_present_flag.into(),
        );
        flags.set_entropy_coding_mode_flag(pps.entropy_coding_mode_flag.into());
        flags.set_pic_scaling_matrix_present_flag(pps.pic_scaling_matrix_present_flag.into());

        let scaling_lists = Box::new(std_sps::scaling_lists(
            pps.pic_scaling_matrix_present_flag,
            &pps.scaling_lists_4x4,
            &pps.scaling_lists_8x8,
        ));
        let mut std = video::StdVideoH264PictureParameterSet::zeroed();
        std.flags = flags;
        std.seq_parameter_set_id = pps.seq_parameter_set_id;
        std.pic_parameter_set_id = pps.pic_parameter_set_id;
        std.num_ref_idx_l0_default_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
        std.num_ref_idx_l1_default_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;
        std.weighted_bipred_idc =
            video::StdVideoH264WeightedBipredIdc(i32::from(pps.weighted_bipred_idc));
        std.pic_init_qp_minus26 = pps.pic_init_qp_minus26;
        std.pic_init_qs_minus26 = pps.pic_init_qs_minus26;
        std.chroma_qp_index_offset = pps.chroma_qp_index_offset;
        std.second_chroma_qp_index_offset = pps.second_chroma_qp_index_offset;
        std.pScalingLists = if pps.pic_scaling_matrix_present_flag {
            &raw const *scaling_lists
        } else {
            std::ptr::null()
        };
        Self {
            pps: std,
            _scaling_lists: scaling_lists,
        }
    }

    /// The structure; its pointer is valid while `self` lives.
    pub(crate) fn std(&self) -> &video::StdVideoH264PictureParameterSet {
        &self.pps
    }
}
