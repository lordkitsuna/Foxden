//! `EncodeParameterSets`: the SPS and PPS an `H264Encoder` writes, as
//! Vulkan Video std structures.

use vulkanalia::vk::video;

use crate::h264_encode_settings::H264EncodeSettings;
use crate::vulkan::std_level;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `frame_num` counts modulo 2^(4 + this).
pub(crate) const LOG2_MAX_FRAME_NUM_MINUS4: u8 = 4;

/// The SPS (with its VUI) and PPS, boxed so the SPS's pointer to its VUI
/// survives a move.
pub(crate) struct EncodeParameterSets {
    sps: video::StdVideoH264SequenceParameterSet,
    pps: video::StdVideoH264PictureParameterSet,
    _vui: Box<video::StdVideoH264SequenceParameterSetVui>,
}

impl EncodeParameterSets {
    /// Sets for `settings` at `level_idc`: High profile, picture order
    /// count type 2 (output order is decode order), one reference frame,
    /// CABAC, cropped to the picture size.
    pub(crate) fn new(settings: &H264EncodeSettings, level_idc: u8) -> Self {
        let size = settings.macroblocks();
        let (width_mbs, height_mbs) = (size.columns, size.rows);
        let vui = Box::new(vui(settings));

        let mut flags = video::StdVideoH264SpsFlags::zeroed();
        flags.set_frame_mbs_only_flag(1);
        flags.set_direct_8x8_inference_flag(1);
        flags.set_vui_parameters_present_flag(1);
        // Cropping counts chroma samples (2 luma samples each way).
        let crop_right = (width_mbs * 16 - settings.width) / 2;
        let crop_bottom = (height_mbs * 16 - settings.height) / 2;
        flags.set_frame_cropping_flag(u32::from(crop_right != 0 || crop_bottom != 0));

        let mut sps = video::StdVideoH264SequenceParameterSet::zeroed();
        sps.flags = flags;
        sps.profile_idc = video::STD_VIDEO_H264_PROFILE_IDC_HIGH;
        sps.level_idc = std_level::h264_idc(level_idc);
        sps.chroma_format_idc = video::STD_VIDEO_H264_CHROMA_FORMAT_IDC_420;
        sps.log2_max_frame_num_minus4 = LOG2_MAX_FRAME_NUM_MINUS4;
        sps.pic_order_cnt_type = video::STD_VIDEO_H264_POC_TYPE_2;
        sps.max_num_ref_frames = 1;
        sps.pic_width_in_mbs_minus1 = width_mbs - 1;
        sps.pic_height_in_map_units_minus1 = height_mbs - 1;
        sps.frame_crop_right_offset = crop_right;
        sps.frame_crop_bottom_offset = crop_bottom;
        sps.pSequenceParameterSetVui = &raw const *vui;

        let mut pps_flags = video::StdVideoH264PpsFlags::zeroed();
        pps_flags.set_entropy_coding_mode_flag(1);
        pps_flags.set_deblocking_filter_control_present_flag(1);
        let mut pps = video::StdVideoH264PictureParameterSet::zeroed();
        pps.flags = pps_flags;
        pps.weighted_bipred_idc = video::STD_VIDEO_H264_WEIGHTED_BIPRED_IDC_DEFAULT;
        Self {
            sps,
            pps,
            _vui: vui,
        }
    }

    /// The SPS; its VUI pointer is valid while `self` lives.
    pub(crate) fn sps(&self) -> &video::StdVideoH264SequenceParameterSet {
        &self.sps
    }

    pub(crate) fn pps(&self) -> &video::StdVideoH264PictureParameterSet {
        &self.pps
    }
}

/// Colour, square pixels, timing and "no reordering" (so players need
/// not wait for later pictures).
fn vui(settings: &H264EncodeSettings) -> video::StdVideoH264SequenceParameterSetVui {
    let mut flags = video::StdVideoH264SpsVuiFlags::zeroed();
    flags.set_aspect_ratio_info_present_flag(1);
    flags.set_video_signal_type_present_flag(1);
    flags.set_video_full_range_flag(u32::from(settings.colour.full_range));
    flags.set_color_description_present_flag(1);
    flags.set_timing_info_present_flag(1);
    flags.set_fixed_frame_rate_flag(1);
    flags.set_bitstream_restriction_flag(1);
    let mut vui = video::StdVideoH264SequenceParameterSetVui::zeroed();
    vui.flags = flags;
    vui.aspect_ratio_idc = video::STD_VIDEO_H264_ASPECT_RATIO_IDC_SQUARE;
    // Unspecified video format.
    vui.video_format = 5;
    vui.colour_primaries = settings.colour.primaries.0;
    vui.transfer_characteristics = settings.colour.transfer.0;
    vui.matrix_coefficients = settings.colour.matrix.0;
    // A frame lasts two ticks (one per field).
    vui.num_units_in_tick = settings.frame_rate.denominator;
    vui.time_scale = settings.frame_rate.numerator.saturating_mul(2);
    vui.max_num_reorder_frames = 0;
    vui.max_dec_frame_buffering = 1;
    vui
}
