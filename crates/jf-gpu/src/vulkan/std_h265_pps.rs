//! `StdH265Pps`: an HEVC PPS as Vulkan Video wants it.

use cros_codecs::codec::h265::parser::Pps;
use vulkanalia::vk::video;

use crate::vulkan::std_h265_common;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `StdVideoH265PictureParameterSet` with its scaling lists, boxed so the
/// pointer survives a move.
pub(crate) struct StdH265Pps {
    pps: video::StdVideoH265PictureParameterSet,
    _scaling_lists: Box<video::StdVideoH265ScalingLists>,
}

impl StdH265Pps {
    pub(crate) fn new(pps: &Pps) -> Self {
        let scaling_lists = Box::new(std_h265_common::scaling_lists(&pps.scaling_list));
        let range = &pps.range_extension;
        let scc = &pps.scc_extension;
        let narrow = |value: u32| u8::try_from(value).unwrap_or(u8::MAX);
        let narrow_signed = |value: i32| i8::try_from(value).unwrap_or(0);

        let mut std = video::StdVideoH265PictureParameterSet::zeroed();
        std.flags = flags(pps);
        std.pps_pic_parameter_set_id = pps.pic_parameter_set_id;
        std.pps_seq_parameter_set_id = pps.seq_parameter_set_id;
        std.sps_video_parameter_set_id = pps.sps.video_parameter_set_id;
        std.num_extra_slice_header_bits = pps.num_extra_slice_header_bits;
        std.num_ref_idx_l0_default_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
        std.num_ref_idx_l1_default_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;
        std.init_qp_minus26 = pps.init_qp_minus26;
        std.diff_cu_qp_delta_depth = pps.diff_cu_qp_delta_depth;
        std.pps_cb_qp_offset = pps.cb_qp_offset;
        std.pps_cr_qp_offset = pps.cr_qp_offset;
        std.pps_beta_offset_div2 = pps.beta_offset_div2;
        std.pps_tc_offset_div2 = pps.tc_offset_div2;
        std.log2_parallel_merge_level_minus2 = pps.log2_parallel_merge_level_minus2;
        std.log2_max_transform_skip_block_size_minus2 =
            narrow(range.log2_max_transform_skip_block_size_minus2);
        std.diff_cu_chroma_qp_offset_depth = narrow(range.diff_cu_chroma_qp_offset_depth);
        std.chroma_qp_offset_list_len_minus1 = narrow(range.chroma_qp_offset_list_len_minus1);
        for index in 0..6 {
            std.cb_qp_offset_list[index] = narrow_signed(range.cb_qp_offset_list[index]);
            std.cr_qp_offset_list[index] = narrow_signed(range.cr_qp_offset_list[index]);
        }
        std.log2_sao_offset_scale_luma = narrow(range.log2_sao_offset_scale_luma);
        std.log2_sao_offset_scale_chroma = narrow(range.log2_sao_offset_scale_chroma);
        std.pps_act_y_qp_offset_plus5 = scc.act_y_qp_offset_plus5;
        std.pps_act_cb_qp_offset_plus5 = scc.act_cb_qp_offset_plus5;
        std.pps_act_cr_qp_offset_plus3 = scc.act_cr_qp_offset_plus3;
        std.pps_num_palette_predictor_initializers = scc.num_palette_predictor_initializers;
        std.luma_bit_depth_entry_minus8 = scc.luma_bit_depth_entry_minus8;
        std.chroma_bit_depth_entry_minus8 = scc.chroma_bit_depth_entry_minus8;
        std.num_tile_columns_minus1 = pps.num_tile_columns_minus1;
        std.num_tile_rows_minus1 = pps.num_tile_rows_minus1;
        let tile = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
        for index in 0..19 {
            std.column_width_minus1[index] = tile(pps.column_width_minus1[index]);
        }
        for index in 0..21 {
            std.row_height_minus1[index] = tile(pps.row_height_minus1[index]);
        }
        // Without lists of its own a PPS uses the SPS's.
        if pps.scaling_list_data_present_flag {
            std.pScalingLists = &raw const *scaling_lists;
        }
        Self {
            pps: std,
            _scaling_lists: scaling_lists,
        }
    }

    /// The structure; its pointers are valid while `self` lives.
    pub(crate) fn std(&self) -> &video::StdVideoH265PictureParameterSet {
        &self.pps
    }
}

fn flags(pps: &Pps) -> video::StdVideoH265PpsFlags {
    let mut flags = video::StdVideoH265PpsFlags::zeroed();
    flags.set_dependent_slice_segments_enabled_flag(
        pps.dependent_slice_segments_enabled_flag.into(),
    );
    flags.set_output_flag_present_flag(pps.output_flag_present_flag.into());
    flags.set_sign_data_hiding_enabled_flag(pps.sign_data_hiding_enabled_flag.into());
    flags.set_cabac_init_present_flag(pps.cabac_init_present_flag.into());
    flags.set_constrained_intra_pred_flag(pps.constrained_intra_pred_flag.into());
    flags.set_transform_skip_enabled_flag(pps.transform_skip_enabled_flag.into());
    flags.set_cu_qp_delta_enabled_flag(pps.cu_qp_delta_enabled_flag.into());
    flags.set_pps_slice_chroma_qp_offsets_present_flag(
        pps.slice_chroma_qp_offsets_present_flag.into(),
    );
    flags.set_weighted_pred_flag(pps.weighted_pred_flag.into());
    flags.set_weighted_bipred_flag(pps.weighted_bipred_flag.into());
    flags.set_transquant_bypass_enabled_flag(pps.transquant_bypass_enabled_flag.into());
    flags.set_tiles_enabled_flag(pps.tiles_enabled_flag.into());
    flags.set_entropy_coding_sync_enabled_flag(pps.entropy_coding_sync_enabled_flag.into());
    flags.set_uniform_spacing_flag(pps.uniform_spacing_flag.into());
    flags.set_loop_filter_across_tiles_enabled_flag(
        pps.loop_filter_across_tiles_enabled_flag.into(),
    );
    flags.set_pps_loop_filter_across_slices_enabled_flag(
        pps.loop_filter_across_slices_enabled_flag.into(),
    );
    flags.set_deblocking_filter_control_present_flag(
        pps.deblocking_filter_control_present_flag.into(),
    );
    flags.set_deblocking_filter_override_enabled_flag(
        pps.deblocking_filter_override_enabled_flag.into(),
    );
    flags.set_pps_deblocking_filter_disabled_flag(pps.deblocking_filter_disabled_flag.into());
    flags.set_pps_scaling_list_data_present_flag(pps.scaling_list_data_present_flag.into());
    flags.set_lists_modification_present_flag(pps.lists_modification_present_flag.into());
    flags.set_slice_segment_header_extension_present_flag(
        pps.slice_segment_header_extension_present_flag.into(),
    );
    flags.set_pps_extension_present_flag(pps.extension_present_flag.into());
    flags.set_pps_range_extension_flag(pps.range_extension_flag.into());
    let range = &pps.range_extension;
    flags.set_cross_component_prediction_enabled_flag(
        range.cross_component_prediction_enabled_flag.into(),
    );
    flags.set_chroma_qp_offset_list_enabled_flag(range.chroma_qp_offset_list_enabled_flag.into());
    let scc = &pps.scc_extension;
    flags.set_pps_curr_pic_ref_enabled_flag(scc.curr_pic_ref_enabled_flag.into());
    flags.set_residual_adaptive_colour_transform_enabled_flag(
        scc.residual_adaptive_colour_transform_enabled_flag.into(),
    );
    flags.set_pps_slice_act_qp_offsets_present_flag(scc.slice_act_qp_offsets_present_flag.into());
    flags.set_pps_palette_predictor_initializers_present_flag(
        scc.palette_predictor_initializers_present_flag.into(),
    );
    flags.set_monochrome_palette_flag(scc.monochrome_palette_flag.into());
    flags
}
