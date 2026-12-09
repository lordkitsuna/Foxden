//! `StdAv1Sequence`: an AV1 sequence header as Vulkan's std structure,
//! with the structures it points to.

use cros_codecs::codec::av1::parser::BitDepth;
use cros_codecs::codec::av1::parser::SequenceHeaderObu;
use vulkanalia::vk::video;

use crate::vulkan::std_zeroed::StdZeroedExt;

/// `StdVideoAV1SequenceHeader` and its colour config and timing info,
/// boxed so the pointers between them stay valid when this moves.
pub(crate) struct StdAv1Sequence {
    _colour: Box<video::StdVideoAV1ColorConfig>,
    _timing: Box<video::StdVideoAV1TimingInfo>,
    header: Box<video::StdVideoAV1SequenceHeader>,
}

impl StdAv1Sequence {
    pub(crate) fn new(sequence: &SequenceHeaderObu) -> Self {
        let colour = Box::new(colour_config(sequence));
        let timing = Box::new(timing_info(sequence));
        let mut header = video::StdVideoAV1SequenceHeader::zeroed();
        let flags = &mut header.flags;
        flags.set_still_picture(sequence.still_picture.into());
        flags.set_reduced_still_picture_header(sequence.reduced_still_picture_header.into());
        flags.set_use_128x128_superblock(sequence.use_128x128_superblock.into());
        flags.set_enable_filter_intra(sequence.enable_filter_intra.into());
        flags.set_enable_intra_edge_filter(sequence.enable_intra_edge_filter.into());
        flags.set_enable_interintra_compound(sequence.enable_interintra_compound.into());
        flags.set_enable_masked_compound(sequence.enable_masked_compound.into());
        flags.set_enable_warped_motion(sequence.enable_warped_motion.into());
        flags.set_enable_dual_filter(sequence.enable_dual_filter.into());
        flags.set_enable_order_hint(sequence.enable_order_hint.into());
        flags.set_enable_jnt_comp(sequence.enable_jnt_comp.into());
        flags.set_enable_ref_frame_mvs(sequence.enable_ref_frame_mvs.into());
        flags.set_frame_id_numbers_present_flag(sequence.frame_id_numbers_present_flag.into());
        flags.set_enable_superres(sequence.enable_superres.into());
        flags.set_enable_cdef(sequence.enable_cdef.into());
        flags.set_enable_restoration(sequence.enable_restoration.into());
        flags.set_film_grain_params_present(sequence.film_grain_params_present.into());
        flags.set_timing_info_present_flag(sequence.timing_info_present_flag.into());
        flags.set_initial_display_delay_present_flag(
            sequence.initial_display_delay_present_flag.into(),
        );
        header.seq_profile = video::StdVideoAV1Profile(sequence.seq_profile as i32);
        header.frame_width_bits_minus_1 = sequence.frame_width_bits_minus_1;
        header.frame_height_bits_minus_1 = sequence.frame_height_bits_minus_1;
        header.max_frame_width_minus_1 = sequence.max_frame_width_minus_1;
        header.max_frame_height_minus_1 = sequence.max_frame_height_minus_1;
        header.delta_frame_id_length_minus_2 = narrow(sequence.delta_frame_id_length_minus_2);
        header.additional_frame_id_length_minus_1 =
            narrow(sequence.additional_frame_id_length_minus_1);
        // cros-codecs keeps -1 with order hints off: 0 then.
        header.order_hint_bits_minus_1 =
            u8::try_from(sequence.order_hint_bits_minus_1).unwrap_or_default();
        header.seq_force_integer_mv = narrow(sequence.seq_force_integer_mv);
        header.seq_force_screen_content_tools = narrow(sequence.seq_force_screen_content_tools);
        header.pColorConfig = &raw const *colour;
        header.pTimingInfo = &raw const *timing;
        Self {
            _colour: colour,
            _timing: timing,
            header: Box::new(header),
        }
    }

    pub(crate) fn std(&self) -> &video::StdVideoAV1SequenceHeader {
        &self.header
    }
}

fn colour_config(sequence: &SequenceHeaderObu) -> video::StdVideoAV1ColorConfig {
    let config = &sequence.color_config;
    let mut colour = video::StdVideoAV1ColorConfig::zeroed();
    colour.flags.set_mono_chrome(config.mono_chrome.into());
    colour.flags.set_color_range(config.color_range.into());
    colour
        .flags
        .set_separate_uv_delta_q(config.separate_uv_delta_q.into());
    colour
        .flags
        .set_color_description_present_flag(config.color_description_present_flag.into());
    colour.BitDepth = bit_depth(sequence);
    colour.subsampling_x = config.subsampling_x.into();
    colour.subsampling_y = config.subsampling_y.into();
    colour.color_primaries = video::StdVideoAV1ColorPrimaries(config.color_primaries as i32);
    colour.transfer_characteristics =
        video::StdVideoAV1TransferCharacteristics(config.transfer_characteristics as i32);
    colour.matrix_coefficients =
        video::StdVideoAV1MatrixCoefficients(config.matrix_coefficients as i32);
    colour.chroma_sample_position =
        video::StdVideoAV1ChromaSamplePosition(config.chroma_sample_position as i32);
    colour
}

fn timing_info(sequence: &SequenceHeaderObu) -> video::StdVideoAV1TimingInfo {
    let timing = &sequence.timing_info;
    let mut info = video::StdVideoAV1TimingInfo::zeroed();
    info.flags
        .set_equal_picture_interval(timing.equal_picture_interval.into());
    info.num_units_in_display_tick = timing.num_units_in_display_tick;
    info.time_scale = timing.time_scale;
    info.num_ticks_per_picture_minus_1 = timing.num_ticks_per_picture_minus_1;
    info
}

/// The sequence's `BitDepth`.
pub(crate) fn bit_depth(sequence: &SequenceHeaderObu) -> u8 {
    match sequence.bit_depth {
        BitDepth::Depth8 => 8,
        BitDepth::Depth10 => 10,
        BitDepth::Depth12 => 12,
    }
}

/// A syntax element the specification keeps within a byte.
pub(crate) fn narrow(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}
