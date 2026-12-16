//! `Av1SequenceHeader`: the sequence header and operating point an
//! `Av1Encoder` writes, as Vulkan Video std structures.

use vulkanalia::vk::video;

use crate::encode_settings::EncodeSettings;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// Order hints: 2^(1 + this) values. P frames refer one back, so any
/// count serves; 8 bits is customary.
pub(crate) const ORDER_HINT_BITS_MINUS_1: u8 = 7;

/// The sequence header with its colour configuration (boxed so the
/// pointer survives a move) and its one operating point.
pub(crate) struct Av1SequenceHeader {
    header: video::StdVideoAV1SequenceHeader,
    operating_point: video::StdVideoEncodeAV1OperatingPointInfo,
    _colour: Box<video::StdVideoAV1ColorConfig>,
}

impl Av1SequenceHeader {
    /// The header for `settings` at `seq_level_idx` (Main tier): Main
    /// profile, 8-bit 4:2:0, frames of the picture size, order hints, no
    /// frame ids, superres or film grain.
    pub(crate) fn new(settings: &EncodeSettings, seq_level_idx: u8) -> Self {
        let colour = Box::new(colour_config(settings));
        let mut flags = video::StdVideoAV1SequenceHeaderFlags::zeroed();
        flags.set_enable_order_hint(1);
        flags.set_enable_cdef(1);
        let mut header = video::StdVideoAV1SequenceHeader::zeroed();
        header.flags = flags;
        header.seq_profile = video::STD_VIDEO_AV1_PROFILE_MAIN;
        header.frame_width_bits_minus_1 = bits_minus_1(settings.width);
        header.frame_height_bits_minus_1 = bits_minus_1(settings.height);
        header.max_frame_width_minus_1 =
            u16::try_from(settings.width - 1).expect("the level limits sides to 16384");
        header.max_frame_height_minus_1 =
            u16::try_from(settings.height - 1).expect("the level limits sides to 16384");
        header.order_hint_bits_minus_1 = ORDER_HINT_BITS_MINUS_1;
        // No screen content tools; integer motion vectors chosen per
        // frame (moot without them).
        header.seq_force_screen_content_tools = 0;
        header.seq_force_integer_mv =
            u8::try_from(video::STD_VIDEO_AV1_SELECT_INTEGER_MV).expect("a small constant");
        header.pColorConfig = &raw const *colour;
        let mut operating_point = video::StdVideoEncodeAV1OperatingPointInfo::zeroed();
        operating_point.seq_level_idx = seq_level_idx;
        Self {
            header,
            operating_point,
            _colour: colour,
        }
    }

    /// The header; its pointer is valid while `self` lives.
    pub(crate) fn header(&self) -> &video::StdVideoAV1SequenceHeader {
        &self.header
    }

    /// Operating point 0: every layer, Main tier at the level.
    pub(crate) fn operating_point(&self) -> &video::StdVideoEncodeAV1OperatingPointInfo {
        &self.operating_point
    }
}

/// The bits `frame_width_minus_1` (or height) needs, less one.
fn bits_minus_1(size: u32) -> u8 {
    let bits = u32::BITS - (size - 1).max(1).leading_zeros();
    u8::try_from(bits - 1).expect("at most 31")
}

/// 8-bit 4:2:0 in the settings' colours.
fn colour_config(settings: &EncodeSettings) -> video::StdVideoAV1ColorConfig {
    let mut flags = video::StdVideoAV1ColorConfigFlags::zeroed();
    flags.set_color_description_present_flag(1);
    flags.set_color_range(u32::from(settings.colour.full_range));
    let mut colour = video::StdVideoAV1ColorConfig::zeroed();
    colour.flags = flags;
    colour.BitDepth = 8;
    colour.subsampling_x = 1;
    colour.subsampling_y = 1;
    colour.color_primaries =
        video::StdVideoAV1ColorPrimaries(i32::from(settings.colour.primaries.0));
    colour.transfer_characteristics =
        video::StdVideoAV1TransferCharacteristics(i32::from(settings.colour.transfer.0));
    colour.matrix_coefficients =
        video::StdVideoAV1MatrixCoefficients(i32::from(settings.colour.matrix.0));
    colour
}

#[cfg(test)]
mod tests {
    use super::bits_minus_1;

    #[test]
    fn sizes_take_the_bits_their_largest_value_needs() {
        // 1919 needs 11 bits; 1080 - 1 needs 11; 256 - 1 needs 8.
        assert_eq!(bits_minus_1(1920), 10);
        assert_eq!(bits_minus_1(1080), 10);
        assert_eq!(bits_minus_1(256), 7);
        assert_eq!(bits_minus_1(257), 8);
        assert_eq!(bits_minus_1(2), 0);
    }
}
