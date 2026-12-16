//! `StdH265Vps`: an HEVC VPS as Vulkan Video wants it.

use cros_codecs::codec::h265::parser::Sps;
use cros_codecs::codec::h265::parser::Vps;
use vulkanalia::vk::video;

use crate::vulkan::std_h265_common;
use crate::vulkan::std_h265_common::Buffering;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `StdVideoH265VideoParameterSet` with what it points to, boxed so the
/// pointers survive a move.
pub(crate) struct StdH265Vps {
    vps: video::StdVideoH265VideoParameterSet,
    _profile_tier_level: Box<video::StdVideoH265ProfileTierLevel>,
    _buffering: Box<video::StdVideoH265DecPicBufMgr>,
}

impl StdH265Vps {
    pub(crate) fn new(vps: &Vps) -> Self {
        let mut flags = video::StdVideoH265VpsFlags::zeroed();
        flags.set_vps_temporal_id_nesting_flag(vps.temporal_id_nesting_flag.into());
        flags.set_vps_sub_layer_ordering_info_present_flag(
            vps.sub_layer_ordering_info_present_flag.into(),
        );
        flags.set_vps_timing_info_present_flag(vps.timing_info_present_flag.into());
        flags.set_vps_poc_proportional_to_timing_flag(vps.poc_proportional_to_timing_flag.into());
        let profile_tier_level =
            Box::new(std_h265_common::profile_tier_level(&vps.profile_tier_level));
        let buffering = Box::new(std_h265_common::picture_buffering(&Buffering {
            max_dec_pic_buffering_minus1: &vps.max_dec_pic_buffering_minus1,
            max_num_reorder_pics: &vps.max_num_reorder_pics,
            max_latency_increase_plus1: &vps.max_latency_increase_plus1,
        }));
        let mut std = video::StdVideoH265VideoParameterSet::zeroed();
        std.flags = flags;
        std.vps_video_parameter_set_id = vps.video_parameter_set_id;
        std.vps_max_sub_layers_minus1 = vps.max_sub_layers_minus1;
        std.vps_num_units_in_tick = vps.num_units_in_tick;
        std.vps_time_scale = vps.time_scale;
        std.vps_num_ticks_poc_diff_one_minus1 = vps.num_ticks_poc_diff_one_minus1;
        std.pProfileTierLevel = &raw const *profile_tier_level;
        std.pDecPicBufMgr = &raw const *buffering;
        Self {
            vps: std,
            _profile_tier_level: profile_tier_level,
            _buffering: buffering,
        }
    }

    /// A VPS standing in for one the stream never sent, made from what
    /// the SPS repeats.
    pub(crate) fn from_sps(sps: &Sps) -> Self {
        let mut flags = video::StdVideoH265VpsFlags::zeroed();
        flags.set_vps_temporal_id_nesting_flag(sps.temporal_id_nesting_flag.into());
        flags.set_vps_sub_layer_ordering_info_present_flag(
            sps.sub_layer_ordering_info_present_flag.into(),
        );
        let profile_tier_level =
            Box::new(std_h265_common::profile_tier_level(&sps.profile_tier_level));
        let buffering = Box::new(std_h265_common::picture_buffering(&Buffering {
            max_dec_pic_buffering_minus1: &sps.max_dec_pic_buffering_minus1,
            max_num_reorder_pics: &sps.max_num_reorder_pics,
            max_latency_increase_plus1: &sps.max_latency_increase_plus1,
        }));
        let mut std = video::StdVideoH265VideoParameterSet::zeroed();
        std.flags = flags;
        std.vps_video_parameter_set_id = sps.video_parameter_set_id;
        std.vps_max_sub_layers_minus1 = sps.max_sub_layers_minus1;
        std.pProfileTierLevel = &raw const *profile_tier_level;
        std.pDecPicBufMgr = &raw const *buffering;
        Self {
            vps: std,
            _profile_tier_level: profile_tier_level,
            _buffering: buffering,
        }
    }

    /// The structure; its pointers are valid while `self` lives.
    pub(crate) fn std(&self) -> &video::StdVideoH265VideoParameterSet {
        &self.vps
    }
}
