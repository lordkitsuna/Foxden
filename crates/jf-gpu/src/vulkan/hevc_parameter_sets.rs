//! `HevcParameterSets`: the VPS, SPS and PPS an `HevcEncoder` writes, as
//! Vulkan Video std structures.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::encode_settings::EncodeSettings;
use crate::vulkan::std_level;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// Picture order count LSBs: 2^(4 + this). P pictures refer one back,
/// so any count serves; 8 bits is customary.
const LOG2_MAX_PIC_ORDER_CNT_LSB_MINUS4: u8 = 4;

/// The block sizes the device codes with, as log2 of luma samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockSizes {
    /// The coding tree block (the largest coding block).
    pub(crate) coding_tree: u8,
    /// The smallest coding block: larger than the smallest transform
    /// (7.4.3.2.1), at least 8x8.
    pub(crate) min_coding: u8,
    pub(crate) min_transform: u8,
    pub(crate) max_transform: u8,
}

/// The parameter sets and what they point to, boxed so the pointers
/// survive a move.
pub(crate) struct HevcParameterSets {
    vps: video::StdVideoH265VideoParameterSet,
    sps: video::StdVideoH265SequenceParameterSet,
    pps: video::StdVideoH265PictureParameterSet,
    _parts: Box<Parts>,
}

/// What the VPS and SPS point to.
struct Parts {
    profile_tier_level: video::StdVideoH265ProfileTierLevel,
    buffering: video::StdVideoH265DecPicBufMgr,
    vui: video::StdVideoH265SequenceParameterSetVui,
}

impl HevcParameterSets {
    /// Sets for `settings` at `level_idc` (thirty times the level), coded
    /// at `extent` (cropped to the picture size) with the device's
    /// `blocks`: Main profile, Main tier, one reference picture, no
    /// reordering.
    pub(crate) fn new(
        settings: &EncodeSettings,
        level_idc: u8,
        extent: vk::Extent2D,
        blocks: BlockSizes,
    ) -> Self {
        let parts = Box::new(Parts {
            profile_tier_level: profile_tier_level(level_idc),
            buffering: buffering(),
            vui: vui(settings),
        });
        let mut vps_flags = video::StdVideoH265VpsFlags::zeroed();
        vps_flags.set_vps_temporal_id_nesting_flag(1);
        vps_flags.set_vps_sub_layer_ordering_info_present_flag(1);
        let mut vps = video::StdVideoH265VideoParameterSet::zeroed();
        vps.flags = vps_flags;
        vps.pDecPicBufMgr = &raw const parts.buffering;
        vps.pProfileTierLevel = &raw const parts.profile_tier_level;

        let mut sps = sequence(settings, extent, blocks);
        sps.pProfileTierLevel = &raw const parts.profile_tier_level;
        sps.pDecPicBufMgr = &raw const parts.buffering;
        sps.pSequenceParameterSetVui = &raw const parts.vui;

        let mut pps_flags = video::StdVideoH265PpsFlags::zeroed();
        // Rate control varies the quantiser within a picture.
        pps_flags.set_cu_qp_delta_enabled_flag(1);
        pps_flags.set_pps_loop_filter_across_slices_enabled_flag(1);
        let mut pps = video::StdVideoH265PictureParameterSet::zeroed();
        pps.flags = pps_flags;
        Self {
            vps,
            sps,
            pps,
            _parts: parts,
        }
    }

    /// The VPS; its pointers are valid while `self` lives.
    pub(crate) fn vps(&self) -> &video::StdVideoH265VideoParameterSet {
        &self.vps
    }

    /// The SPS; its pointers are valid while `self` lives.
    pub(crate) fn sps(&self) -> &video::StdVideoH265SequenceParameterSet {
        &self.sps
    }

    pub(crate) fn pps(&self) -> &video::StdVideoH265PictureParameterSet {
        &self.pps
    }
}

/// The SPS without its pointers.
fn sequence(
    settings: &EncodeSettings,
    extent: vk::Extent2D,
    blocks: BlockSizes,
) -> video::StdVideoH265SequenceParameterSet {
    // The conformance window counts chroma samples (2 luma each way).
    let crop_right = (extent.width - settings.width) / 2;
    let crop_bottom = (extent.height - settings.height) / 2;
    let mut flags = video::StdVideoH265SpsFlags::zeroed();
    flags.set_sps_temporal_id_nesting_flag(1);
    flags.set_sps_sub_layer_ordering_info_present_flag(1);
    flags.set_conformance_window_flag(u32::from(crop_right != 0 || crop_bottom != 0));
    flags.set_amp_enabled_flag(1);
    flags.set_sample_adaptive_offset_enabled_flag(1);
    flags.set_vui_parameters_present_flag(1);
    let mut sps = video::StdVideoH265SequenceParameterSet::zeroed();
    sps.flags = flags;
    sps.chroma_format_idc = video::STD_VIDEO_H265_CHROMA_FORMAT_IDC_420;
    sps.pic_width_in_luma_samples = extent.width;
    sps.pic_height_in_luma_samples = extent.height;
    sps.log2_max_pic_order_cnt_lsb_minus4 = LOG2_MAX_PIC_ORDER_CNT_LSB_MINUS4;
    sps.log2_min_luma_coding_block_size_minus3 = blocks.min_coding - 3;
    sps.log2_diff_max_min_luma_coding_block_size = blocks.coding_tree - blocks.min_coding;
    sps.log2_min_luma_transform_block_size_minus2 = blocks.min_transform - 2;
    sps.log2_diff_max_min_luma_transform_block_size = blocks.max_transform - blocks.min_transform;
    // The deepest the specification allows (7.4.3.2.1): the encoder
    // picks within it.
    let depth = blocks.coding_tree - blocks.min_transform;
    sps.max_transform_hierarchy_depth_inter = depth;
    sps.max_transform_hierarchy_depth_intra = depth;
    sps.conf_win_right_offset = crop_right;
    sps.conf_win_bottom_offset = crop_bottom;
    sps
}

/// Main profile, Main tier, progressive frames.
fn profile_tier_level(level_idc: u8) -> video::StdVideoH265ProfileTierLevel {
    let mut flags = video::StdVideoH265ProfileTierLevelFlags::zeroed();
    flags.set_general_progressive_source_flag(1);
    flags.set_general_frame_only_constraint_flag(1);
    let mut std = video::StdVideoH265ProfileTierLevel::zeroed();
    std.flags = flags;
    std.general_profile_idc = video::STD_VIDEO_H265_PROFILE_IDC_MAIN;
    std.general_level_idc = std_level::hevc_idc(level_idc);
    std
}

/// Two pictures buffered (the current one and its reference), none
/// reordered.
fn buffering() -> video::StdVideoH265DecPicBufMgr {
    let mut std = video::StdVideoH265DecPicBufMgr::zeroed();
    std.max_dec_pic_buffering_minus1[0] = 1;
    std
}

/// Colour, square pixels and timing.
fn vui(settings: &EncodeSettings) -> video::StdVideoH265SequenceParameterSetVui {
    let mut flags = video::StdVideoH265SpsVuiFlags::zeroed();
    flags.set_aspect_ratio_info_present_flag(1);
    flags.set_video_signal_type_present_flag(1);
    flags.set_video_full_range_flag(u32::from(settings.colour.full_range));
    flags.set_colour_description_present_flag(1);
    flags.set_vui_timing_info_present_flag(1);
    let mut vui = video::StdVideoH265SequenceParameterSetVui::zeroed();
    vui.flags = flags;
    vui.aspect_ratio_idc = video::STD_VIDEO_H265_ASPECT_RATIO_IDC_SQUARE;
    // Unspecified video format.
    vui.video_format = 5;
    vui.colour_primaries = settings.colour.primaries.0;
    vui.transfer_characteristics = settings.colour.transfer.0;
    vui.matrix_coeffs = settings.colour.matrix.0;
    // A tick per frame.
    vui.vui_num_units_in_tick = settings.frame_rate.denominator;
    vui.vui_time_scale = settings.frame_rate.numerator;
    vui
}
