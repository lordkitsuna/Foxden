//! `StdH265Sps`: an HEVC SPS as Vulkan Video wants it.

use cros_codecs::codec::h265::parser::ShortTermRefPicSet;
use cros_codecs::codec::h265::parser::Sps;
use vulkanalia::vk::video;

use crate::vulkan::std_h265_common;
use crate::vulkan::std_h265_common::Buffering;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `StdVideoH265SequenceParameterSet` with what it points to, boxed so
/// the pointers survive a move.
pub(crate) struct StdH265Sps {
    sps: video::StdVideoH265SequenceParameterSet,
    _profile_tier_level: Box<video::StdVideoH265ProfileTierLevel>,
    _buffering: Box<video::StdVideoH265DecPicBufMgr>,
    _scaling_lists: Box<video::StdVideoH265ScalingLists>,
    _short_term_sets: Box<[video::StdVideoH265ShortTermRefPicSet]>,
    _long_term: Box<video::StdVideoH265LongTermRefPicsSps>,
}

impl StdH265Sps {
    pub(crate) fn new(sps: &Sps) -> Self {
        let profile_tier_level =
            Box::new(std_h265_common::profile_tier_level(&sps.profile_tier_level));
        let buffering = Box::new(std_h265_common::picture_buffering(&Buffering {
            max_dec_pic_buffering_minus1: &sps.max_dec_pic_buffering_minus1,
            max_num_reorder_pics: &sps.max_num_reorder_pics,
            max_latency_increase_plus1: &sps.max_latency_increase_plus1,
        }));
        let scaling_lists = Box::new(if sps.scaling_list_data_present_flag {
            std_h265_common::scaling_lists(&sps.scaling_list)
        } else {
            std_h265_common::default_scaling_lists()
        });
        let count = usize::from(sps.num_short_term_ref_pic_sets);
        let mut short_term_sets = Vec::with_capacity(count);
        for set in sps.short_term_ref_pic_set.iter().take(count) {
            short_term_sets.push(short_term_set(set));
        }
        let short_term_sets = short_term_sets.into_boxed_slice();
        let long_term = Box::new(long_term_sets(sps));

        let mut std = values(sps);
        std.pProfileTierLevel = &raw const *profile_tier_level;
        std.pDecPicBufMgr = &raw const *buffering;
        if sps.scaling_list_enabled_flag {
            std.pScalingLists = &raw const *scaling_lists;
        }
        if !short_term_sets.is_empty() {
            std.pShortTermRefPicSet = short_term_sets.as_ptr();
        }
        if sps.long_term_ref_pics_present_flag {
            std.pLongTermRefPicsSps = &raw const *long_term;
        }
        Self {
            sps: std,
            _profile_tier_level: profile_tier_level,
            _buffering: buffering,
            _scaling_lists: scaling_lists,
            _short_term_sets: short_term_sets,
            _long_term: long_term,
        }
    }

    /// The structure; its pointers are valid while `self` lives.
    pub(crate) fn std(&self) -> &video::StdVideoH265SequenceParameterSet {
        &self.sps
    }
}

/// The SPS's values, without the structures it points to.
fn values(sps: &Sps) -> video::StdVideoH265SequenceParameterSet {
    let mut std = video::StdVideoH265SequenceParameterSet::zeroed();
    std.flags = flags(sps);
    std.chroma_format_idc = video::StdVideoH265ChromaFormatIdc(i32::from(sps.chroma_format_idc));
    std.pic_width_in_luma_samples = u32::from(sps.pic_width_in_luma_samples);
    std.pic_height_in_luma_samples = u32::from(sps.pic_height_in_luma_samples);
    std.sps_video_parameter_set_id = sps.video_parameter_set_id;
    std.sps_max_sub_layers_minus1 = sps.max_sub_layers_minus1;
    std.sps_seq_parameter_set_id = sps.seq_parameter_set_id;
    std.bit_depth_luma_minus8 = sps.bit_depth_luma_minus8;
    std.bit_depth_chroma_minus8 = sps.bit_depth_chroma_minus8;
    std.log2_max_pic_order_cnt_lsb_minus4 = sps.log2_max_pic_order_cnt_lsb_minus4;
    std.log2_min_luma_coding_block_size_minus3 = sps.log2_min_luma_coding_block_size_minus3;
    std.log2_diff_max_min_luma_coding_block_size = sps.log2_diff_max_min_luma_coding_block_size;
    std.log2_min_luma_transform_block_size_minus2 = sps.log2_min_luma_transform_block_size_minus2;
    std.log2_diff_max_min_luma_transform_block_size =
        sps.log2_diff_max_min_luma_transform_block_size;
    std.max_transform_hierarchy_depth_inter = sps.max_transform_hierarchy_depth_inter;
    std.max_transform_hierarchy_depth_intra = sps.max_transform_hierarchy_depth_intra;
    std.num_short_term_ref_pic_sets = sps.num_short_term_ref_pic_sets;
    std.num_long_term_ref_pics_sps = sps.num_long_term_ref_pics_sps;
    std.pcm_sample_bit_depth_luma_minus1 = sps.pcm_sample_bit_depth_luma_minus1;
    std.pcm_sample_bit_depth_chroma_minus1 = sps.pcm_sample_bit_depth_chroma_minus1;
    std.log2_min_pcm_luma_coding_block_size_minus3 = sps.log2_min_pcm_luma_coding_block_size_minus3;
    std.log2_diff_max_min_pcm_luma_coding_block_size =
        sps.log2_diff_max_min_pcm_luma_coding_block_size;
    let scc = &sps.scc_extension;
    std.palette_max_size = scc.palette_max_size;
    std.delta_palette_max_predictor_size = scc.delta_palette_max_predictor_size;
    std.motion_vector_resolution_control_idc = scc.motion_vector_resolution_control_idc;
    std.sps_num_palette_predictor_initializers_minus1 =
        scc.num_palette_predictor_initializer_minus1;
    std.conf_win_left_offset = sps.conf_win_left_offset;
    std.conf_win_right_offset = sps.conf_win_right_offset;
    std.conf_win_top_offset = sps.conf_win_top_offset;
    std.conf_win_bottom_offset = sps.conf_win_bottom_offset;
    std
}

fn flags(sps: &Sps) -> video::StdVideoH265SpsFlags {
    let mut flags = video::StdVideoH265SpsFlags::zeroed();
    flags.set_sps_temporal_id_nesting_flag(sps.temporal_id_nesting_flag.into());
    flags.set_separate_colour_plane_flag(sps.separate_colour_plane_flag.into());
    flags.set_conformance_window_flag(sps.conformance_window_flag.into());
    flags.set_sps_sub_layer_ordering_info_present_flag(
        sps.sub_layer_ordering_info_present_flag.into(),
    );
    flags.set_scaling_list_enabled_flag(sps.scaling_list_enabled_flag.into());
    flags.set_sps_scaling_list_data_present_flag(sps.scaling_list_data_present_flag.into());
    flags.set_amp_enabled_flag(sps.amp_enabled_flag.into());
    flags.set_sample_adaptive_offset_enabled_flag(sps.sample_adaptive_offset_enabled_flag.into());
    flags.set_pcm_enabled_flag(sps.pcm_enabled_flag.into());
    flags.set_pcm_loop_filter_disabled_flag(sps.pcm_loop_filter_disabled_flag.into());
    flags.set_long_term_ref_pics_present_flag(sps.long_term_ref_pics_present_flag.into());
    flags.set_sps_temporal_mvp_enabled_flag(sps.temporal_mvp_enabled_flag.into());
    flags.set_strong_intra_smoothing_enabled_flag(sps.strong_intra_smoothing_enabled_flag.into());
    // Decoding needs nothing from the VUI.
    flags.set_vui_parameters_present_flag(0);
    flags.set_sps_extension_present_flag(sps.extension_present_flag.into());
    flags.set_sps_range_extension_flag(sps.range_extension_flag.into());
    let range = &sps.range_extension;
    flags.set_transform_skip_rotation_enabled_flag(
        range.transform_skip_rotation_enabled_flag.into(),
    );
    flags.set_transform_skip_context_enabled_flag(range.transform_skip_context_enabled_flag.into());
    flags.set_implicit_rdpcm_enabled_flag(range.implicit_rdpcm_enabled_flag.into());
    flags.set_explicit_rdpcm_enabled_flag(range.explicit_rdpcm_enabled_flag.into());
    flags.set_extended_precision_processing_flag(range.extended_precision_processing_flag.into());
    flags.set_intra_smoothing_disabled_flag(range.intra_smoothing_disabled_flag.into());
    flags.set_high_precision_offsets_enabled_flag(range.high_precision_offsets_enabled_flag.into());
    flags.set_persistent_rice_adaptation_enabled_flag(
        range.persistent_rice_adaptation_enabled_flag.into(),
    );
    flags.set_cabac_bypass_alignment_enabled_flag(range.cabac_bypass_alignment_enabled_flag.into());
    flags.set_sps_scc_extension_flag(sps.scc_extension_flag.into());
    let scc = &sps.scc_extension;
    flags.set_sps_curr_pic_ref_enabled_flag(scc.curr_pic_ref_enabled_flag.into());
    flags.set_palette_mode_enabled_flag(scc.palette_mode_enabled_flag.into());
    flags.set_sps_palette_predictor_initializers_present_flag(
        scc.palette_predictor_initializers_present_flag.into(),
    );
    flags.set_intra_boundary_filtering_disabled_flag(
        scc.intra_boundary_filtering_disabled_flag.into(),
    );
    flags
}

/// A short-term set given explicitly: the parser has resolved sets
/// predicted from others into their deltas (7.4.8), which describe the
/// same set.
pub(crate) fn short_term_set(set: &ShortTermRefPicSet) -> video::StdVideoH265ShortTermRefPicSet {
    let mut std = video::StdVideoH265ShortTermRefPicSet::zeroed();
    std.num_negative_pics = set.num_negative_pics;
    std.num_positive_pics = set.num_positive_pics;
    let mut previous = 0_i32;
    for index in 0..usize::from(set.num_negative_pics).min(16) {
        let delta = set.delta_poc_s0[index];
        std.delta_poc_s0_minus1[index] = u16::try_from(previous - delta - 1).unwrap_or(0);
        previous = delta;
        if set.used_by_curr_pic_s0[index] {
            std.used_by_curr_pic_s0_flag |= 1 << index;
        }
    }
    let mut previous = 0_i32;
    for index in 0..usize::from(set.num_positive_pics).min(16) {
        let delta = set.delta_poc_s1[index];
        std.delta_poc_s1_minus1[index] = u16::try_from(delta - previous - 1).unwrap_or(0);
        previous = delta;
        if set.used_by_curr_pic_s1[index] {
            std.used_by_curr_pic_s1_flag |= 1 << index;
        }
    }
    std
}

fn long_term_sets(sps: &Sps) -> video::StdVideoH265LongTermRefPicsSps {
    let mut std = video::StdVideoH265LongTermRefPicsSps::zeroed();
    for index in 0..usize::from(sps.num_long_term_ref_pics_sps).min(32) {
        std.lt_ref_pic_poc_lsb_sps[index] = sps.lt_ref_pic_poc_lsb_sps[index];
        if sps.used_by_curr_pic_lt_sps_flag[index] {
            std.used_by_curr_pic_lt_sps_flag |= 1 << index;
        }
    }
    std
}
