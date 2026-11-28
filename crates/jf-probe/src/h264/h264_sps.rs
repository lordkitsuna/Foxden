//! `Sps`: an H.264 sequence parameter set, as far as ffmpeg's decoder and
//! parser use it for stream parameters (`ff_h264_decode_seq_parameter_set`).

use crate::bit_reader::BitReader;
use crate::bit_reader::unescape_nal;

/// The profiles whose SPS carries chroma format and bit depth.
const HIGH_PROFILES: [u32; 11] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 144];

/// VUI fields ffprobe's values come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one per VUI flag")]
pub struct Vui {
    /// The sample aspect ratio (0/1 when absent, 0/0 for an unknown index).
    pub sar: (u32, u32),
    pub video_signal_type: bool,
    pub full_range: bool,
    /// Primaries, transfer, matrix, when described.
    pub colour_description: Option<(u32, u32, u32)>,
    pub pic_struct_present: bool,
    /// `CpbDpbDelaysPresentFlag`: HRD parameters are present.
    pub cpb_dpb_delays: bool,
    pub cpb_removal_delay_length: usize,
    pub dpb_output_delay_length: usize,
}

/// One SPS.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sps {
    pub id: u32,
    pub profile_idc: u32,
    pub constraint_flags: u32,
    pub level_idc: u32,
    pub chroma_format_idc: u32,
    pub bit_depth: u32,
    pub log2_max_frame_num: usize,
    pub poc_type: u32,
    pub log2_max_poc_lsb: usize,
    pub delta_pic_order_always_zero: bool,
    pub offset_for_top_to_bottom_field: i32,
    pub ref_frame_count: u32,
    pub frame_mbs_only: bool,
    pub vui: Vui,
}

impl Sps {
    /// Parses an SPS NAL unit (header byte included); `None` where ffmpeg
    /// would reject it.
    #[must_use]
    pub fn parse(nal: &[u8]) -> Option<Self> {
        let payload = unescape_nal(nal.get(1..)?);
        let mut bits = BitReader::new(&payload);
        let mut sps = Self {
            profile_idc: bits.read(8)?,
            ..Self::default()
        };
        // ffmpeg numbers the flags from constraint_set0 in bit 0.
        for flag in 0..6 {
            sps.constraint_flags |= u32::from(bits.flag()?) << flag;
        }
        bits.skip(2)?;
        sps.level_idc = bits.read(8)?;
        sps.id = bits.ue()?;
        if sps.id >= 32 {
            return None;
        }
        (sps.chroma_format_idc, sps.bit_depth) = (1, 8);
        if HIGH_PROFILES.contains(&sps.profile_idc) {
            sps.read_formats(&mut bits)?;
        }
        sps.log2_max_frame_num = usize::try_from(bits.ue()?).ok()? + 4;
        if !(4..=16).contains(&sps.log2_max_frame_num) {
            return None;
        }
        sps.read_poc(&mut bits)?;
        sps.ref_frame_count = bits.ue()?;
        if sps.ref_frame_count > 16 {
            return None;
        }
        bits.skip(1)?; // gaps in frame_num allowed
        bits.ue()?; // width in macroblocks
        bits.ue()?; // height in map units
        sps.frame_mbs_only = bits.flag()?;
        if !sps.frame_mbs_only {
            bits.skip(1)?; // MBAFF
        }
        bits.skip(1)?; // direct 8x8 inference
        if bits.flag()? {
            for _ in 0..4 {
                bits.ue()?; // cropping
            }
        }
        if bits.flag()? {
            sps.vui = read_vui(&mut bits)?;
        }
        Some(sps)
    }

    /// High profiles: chroma format, bit depth and scaling lists.
    fn read_formats(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        self.chroma_format_idc = bits.ue()?;
        if self.chroma_format_idc > 3 || (self.chroma_format_idc == 3 && bits.flag()?) {
            return None;
        }
        let (luma, chroma) = (bits.ue()? + 8, bits.ue()? + 8);
        if luma != chroma || !(8..=14).contains(&luma) {
            return None;
        }
        self.bit_depth = luma;
        bits.skip(1)?; // transform bypass
        if bits.flag()? {
            skip_scaling_matrices(bits, self.chroma_format_idc)?;
        }
        Some(())
    }

    /// The picture order count type and its fields.
    fn read_poc(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        self.poc_type = bits.ue()?;
        match self.poc_type {
            0 => {
                let lsb = bits.ue()?;
                if lsb > 12 {
                    return None;
                }
                self.log2_max_poc_lsb = usize::try_from(lsb).ok()? + 4;
            }
            1 => {
                self.delta_pic_order_always_zero = bits.flag()?;
                bits.se()?; // offset for non-reference pictures
                self.offset_for_top_to_bottom_field = bits.se()?;
                let cycle = bits.ue()?;
                if cycle >= 256 {
                    return None;
                }
                for _ in 0..cycle {
                    bits.se()?;
                }
            }
            2 => {}
            _ => return None,
        }
        Some(())
    }
}

/// `decode_scaling_matrices` for an SPS: the lists are skipped.
fn skip_scaling_matrices(bits: &mut BitReader<'_>, chroma_format_idc: u32) -> Option<()> {
    let eight_by_eight = if chroma_format_idc == 3 { 6 } else { 2 };
    for size in std::iter::repeat_n(16, 6).chain(std::iter::repeat_n(64, eight_by_eight)) {
        if !bits.flag()? {
            continue;
        }
        let (mut last, mut next) = (8_i32, 8_i32);
        for index in 0..size {
            if next != 0 {
                let delta = bits.se()?;
                if !(-128..=127).contains(&delta) {
                    return None;
                }
                next = (last + delta) & 0xFF;
            }
            if index == 0 && next == 0 {
                break;
            }
            if next != 0 {
                last = next;
            }
        }
    }
    Some(())
}

/// `decode_vui_parameters`.
fn read_vui(bits: &mut BitReader<'_>) -> Option<Vui> {
    let mut vui = Vui {
        sar: (0, 1),
        ..Vui::default()
    };
    if bits.flag()? {
        let index = bits.read(8)?;
        vui.sar = match index {
            255 => (bits.read(16)?, bits.read(16)?),
            _ => pixel_aspect(index).unwrap_or((0, 0)),
        };
    }
    if bits.flag()? {
        bits.skip(1)?; // overscan appropriate
    }
    vui.video_signal_type = bits.flag()?;
    if vui.video_signal_type {
        bits.skip(3)?; // video format
        vui.full_range = bits.flag()?;
        if bits.flag()? {
            vui.colour_description = Some((bits.read(8)?, bits.read(8)?, bits.read(8)?));
        }
    }
    if bits.flag()? {
        bits.ue()?;
        bits.ue()?; // chroma sample locations
    }
    // ffmpeg stops at a truncated VUI here and keeps what it has.
    let mut peek = bits.clone();
    if peek.flag() == Some(true) && bits.left() < 10 {
        return Some(vui);
    }
    let Some(()) = read_vui_timing(bits, &mut vui) else {
        return Some(vui);
    };
    Some(vui)
}

/// Timing, HRD and picture-structure parts of the VUI; a truncated tail
/// keeps the earlier fields.
fn read_vui_timing(bits: &mut BitReader<'_>, vui: &mut Vui) -> Option<()> {
    if bits.flag()? {
        bits.skip(65)?; // units in tick, time scale, fixed frame rate
    }
    let nal_hrd = bits.flag()?;
    if nal_hrd {
        read_hrd(bits, vui)?;
    }
    let vcl_hrd = bits.flag()?;
    if vcl_hrd {
        read_hrd(bits, vui)?;
    }
    vui.cpb_dpb_delays = nal_hrd || vcl_hrd;
    if vui.cpb_dpb_delays {
        bits.skip(1)?; // low delay
    }
    vui.pic_struct_present = bits.flag()?;
    Some(())
}

/// `decode_hrd_parameters`: the delay lengths picture timing needs.
fn read_hrd(bits: &mut BitReader<'_>, vui: &mut Vui) -> Option<()> {
    let count = bits.ue()? + 1;
    if count > 32 {
        return None;
    }
    bits.skip(8)?; // bit rate and CPB size scales
    for _ in 0..count {
        bits.ue()?;
        bits.ue()?;
        bits.skip(1)?;
    }
    bits.skip(5)?; // initial CPB removal delay length
    vui.cpb_removal_delay_length = usize::try_from(bits.read(5)?).ok()? + 1;
    vui.dpb_output_delay_length = usize::try_from(bits.read(5)?).ok()? + 1;
    bits.skip(5)?; // time offset length
    Some(())
}

/// `ff_h2645_pixel_aspect`.
fn pixel_aspect(index: u32) -> Option<(u32, u32)> {
    const TABLE: [(u32, u32); 17] = [
        (0, 1),
        (1, 1),
        (12, 11),
        (10, 11),
        (16, 11),
        (40, 33),
        (24, 11),
        (20, 11),
        (32, 11),
        (80, 33),
        (18, 11),
        (15, 11),
        (64, 33),
        (160, 99),
        (4, 3),
        (3, 2),
        (2, 1),
    ];
    TABLE.get(usize::try_from(index).ok()?).copied()
}
