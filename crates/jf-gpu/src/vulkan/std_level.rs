//! The Vulkan Video std headers number levels by position; these turn
//! them back into `CodecLevel`s.

use vulkanalia::vk::video;

use crate::codec_capability::CodecLevel;

#[rustfmt::skip]
/// H.264 levels in `StdVideoH264LevelIdc` order.
const H264: [(u8, u8); 19] = [
    (1, 0), (1, 1), (1, 2), (1, 3), (2, 0), (2, 1), (2, 2), (3, 0), (3, 1), (3, 2),
    (4, 0), (4, 1), (4, 2), (5, 0), (5, 1), (5, 2), (6, 0), (6, 1), (6, 2),
];

#[rustfmt::skip]
/// HEVC levels in `StdVideoH265LevelIdc` order.
const HEVC: [(u8, u8); 13] = [
    (1, 0), (2, 0), (2, 1), (3, 0), (3, 1), (4, 0), (4, 1), (5, 0), (5, 1), (5, 2),
    (6, 0), (6, 1), (6, 2),
];

#[rustfmt::skip]
/// VP9 levels in `StdVideoVP9Level` order.
const VP9: [(u8, u8); 14] = [
    (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 1), (4, 0), (4, 1), (5, 0), (5, 1),
    (5, 2), (6, 0), (6, 1), (6, 2),
];

fn from_table(table: &[(u8, u8)], position: i32) -> Option<CodecLevel> {
    let (major, minor) = *table.get(usize::try_from(position).ok()?)?;
    Some(CodecLevel::new(major, minor))
}

/// The std level for an SPS's `level_idc` (ten times the level; 9 is
/// level 1b, which the std headers number as 1.1).
pub(crate) fn h264_idc(level_idc: u8) -> video::StdVideoH264LevelIdc {
    let wanted = if level_idc == 9 {
        (1, 1)
    } else {
        (level_idc / 10, level_idc % 10)
    };
    let position = H264.iter().position(|&level| level == wanted);
    // An unknown level asks for the highest; the parser accepts only the
    // levels in the table.
    let position = position.unwrap_or(H264.len() - 1);
    video::StdVideoH264LevelIdc(i32::try_from(position).unwrap_or(0))
}

/// The std level for a profile-tier-level's `general_level_idc` (thirty
/// times the level).
pub(crate) fn hevc_idc(level_idc: u8) -> video::StdVideoH265LevelIdc {
    let wanted = (level_idc / 30, level_idc % 30 / 3);
    let position = HEVC.iter().position(|&level| level == wanted);
    // An unknown level asks for the highest; the parser accepts only the
    // levels in the table.
    let position = position.unwrap_or(HEVC.len() - 1);
    video::StdVideoH265LevelIdc(i32::try_from(position).unwrap_or(0))
}

pub(crate) fn h264(level: video::StdVideoH264LevelIdc) -> Option<CodecLevel> {
    from_table(&H264, level.0)
}

pub(crate) fn hevc(level: video::StdVideoH265LevelIdc) -> Option<CodecLevel> {
    from_table(&HEVC, level.0)
}

pub(crate) fn vp9(level: video::StdVideoVP9Level) -> Option<CodecLevel> {
    from_table(&VP9, level.0)
}

/// AV1 levels run 2.0 to 7.3, four minor levels each (the position is
/// the bitstream's `seq_level_idx`).
pub(crate) fn av1(level: video::StdVideoAV1Level) -> Option<CodecLevel> {
    let position = u8::try_from(level.0)
        .ok()
        .filter(|position| *position < 24)?;
    Some(CodecLevel::new(2 + position / 4, position % 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_the_std_header_order() {
        assert_eq!(
            h264(video::STD_VIDEO_H264_LEVEL_IDC_5_1),
            Some(CodecLevel::new(5, 1))
        );
        assert_eq!(
            h264(video::STD_VIDEO_H264_LEVEL_IDC_6_2),
            Some(CodecLevel::new(6, 2))
        );
        assert_eq!(
            hevc(video::STD_VIDEO_H265_LEVEL_IDC_4_1),
            Some(CodecLevel::new(4, 1))
        );
        assert_eq!(
            hevc(video::STD_VIDEO_H265_LEVEL_IDC_6_2),
            Some(CodecLevel::new(6, 2))
        );
        assert_eq!(
            vp9(video::STD_VIDEO_VP9_LEVEL_5_2),
            Some(CodecLevel::new(5, 2))
        );
        assert_eq!(
            av1(video::STD_VIDEO_AV1_LEVEL_5_1),
            Some(CodecLevel::new(5, 1))
        );
        assert_eq!(
            av1(video::STD_VIDEO_AV1_LEVEL_7_3),
            Some(CodecLevel::new(7, 3))
        );
        assert_eq!(h264(video::STD_VIDEO_H264_LEVEL_IDC_MAX_ENUM), None);
        assert_eq!(av1(video::STD_VIDEO_AV1_LEVEL_MAX_ENUM), None);
    }
}
