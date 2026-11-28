//! `Sps`: an HEVC sequence parameter set, as far as ffmpeg's decoder uses
//! it for stream parameters (`ff_hevc_parse_sps`), with its checks up to
//! the VUI fields read here.

use crate::bit_reader::BitReader;
use crate::bit_reader::unescape_nal;
use crate::common_vui::CommonVui;

/// `HEVC_MAX_SUB_LAYERS`, `HEVC_MAX_SPS_COUNT`, `HEVC_MAX_DPB_SIZE`,
/// `HEVC_MAX_REFS`, `HEVC_MAX_SHORT_TERM_REF_PIC_SETS`,
/// `HEVC_MAX_LONG_TERM_REF_PICS`.
const MAX_SUB_LAYERS: u32 = 7;
const MAX_SPS_COUNT: u32 = 16;
const MAX_DPB_SIZE: u32 = 16;
const MAX_REFS: u32 = 16;
const MAX_SHORT_TERM_SETS: u32 = 64;
const MAX_LONG_TERM_PICTURES: u32 = 32;
/// Bits in a `profile_tier_level` profile part.
const PROFILE_BITS: usize = 2 + 1 + 5 + 32 + 4 + 43 + 1;

/// Chroma subsampling by `chroma_format_idc` (`hevc_sub_width_c`,
/// `hevc_sub_height_c`).
const SUB_WIDTH: [u32; 4] = [1, 2, 2, 1];
const SUB_HEIGHT: [u32; 4] = [1, 2, 1, 1];

/// One SPS of the base layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sps {
    pub id: u32,
    pub vps_id: u32,
    /// `general_profile_idc`, or the first compatible profile when 0.
    pub profile_idc: u32,
    pub level_idc: u32,
    pub chroma_format_idc: u32,
    pub bit_depth: u32,
    /// Coded size and the conformance window (left, right, top, bottom).
    pub width: u32,
    pub height: u32,
    pub window: [u32; 4],
    pub vui: Option<CommonVui>,
}

impl Sps {
    /// The picture size after the conformance window.
    #[must_use]
    pub fn output_size(&self) -> (u32, u32) {
        let [left, right, top, bottom] = self.window;
        (self.width - left - right, self.height - top - bottom)
    }

    /// Parses an SPS NAL unit (two header bytes included); `None` where
    /// ffmpeg would reject it, or for another layer.
    #[must_use]
    pub fn parse(nal: &[u8]) -> Option<Self> {
        let layer = ((nal.first()? & 1) << 5) | (nal.get(1)? >> 3);
        if layer != 0 {
            return None;
        }
        let payload = unescape_nal(nal.get(2..)?);
        let mut bits = BitReader::new(&payload);
        let mut sps = Self {
            vps_id: bits.read(4)?,
            ..Self::default()
        };
        let sub_layers = bits.read(3)? + 1;
        if sub_layers > MAX_SUB_LAYERS {
            return None;
        }
        bits.skip(1)?; // temporal id nesting
        sps.read_profile_tier_level(&mut bits, sub_layers)?;
        sps.id = bits.ue()?;
        if sps.id >= MAX_SPS_COUNT {
            return None;
        }
        sps.read_format(&mut bits)?;
        let log2_max_poc_lsb = bits.ue()? + 4;
        if log2_max_poc_lsb > 16 {
            return None;
        }
        read_sub_layer_ordering(&mut bits, sub_layers)?;
        read_block_sizes(&mut bits, sps.width, sps.height)?;
        if bits.flag()? && bits.flag()? {
            skip_scaling_list_data(&mut bits)?;
        }
        bits.skip(2)?; // AMP, SAO
        if bits.flag()? {
            let depths = [bits.read(4)? + 1, bits.read(4)? + 1];
            if depths.iter().any(|depth| *depth > sps.bit_depth) {
                return None;
            }
            bits.ue()?;
            bits.ue()?; // PCM block sizes
            bits.skip(1)?; // PCM loop filter
        }
        skip_short_term_sets(&mut bits)?;
        if bits.flag()? {
            let count = bits.ue()?;
            if count > MAX_LONG_TERM_PICTURES {
                return None;
            }
            let lsb_bits = usize::try_from(log2_max_poc_lsb).ok()?;
            for _ in 0..count {
                bits.skip(lsb_bits + 1)?;
            }
        }
        bits.skip(2)?; // temporal MVP, strong intra smoothing
        if bits.flag()? {
            sps.vui = Some(CommonVui::read(&mut bits)?);
        }
        let [left, right, top, bottom] = sps.window;
        if left.saturating_add(right) >= sps.width || top.saturating_add(bottom) >= sps.height {
            // ffmpeg warns and shows the whole picture.
            sps.window = [0; 4];
        }
        Some(sps)
    }

    /// `parse_ptl`: the general profile and level; sub-layers skipped.
    fn read_profile_tier_level(&mut self, bits: &mut BitReader<'_>, sub_layers: u32) -> Option<()> {
        if bits.left() < PROFILE_BITS {
            return None;
        }
        bits.skip(3)?; // profile space, tier
        self.profile_idc = bits.read(5)?;
        for index in 0..32 {
            if bits.flag()? && self.profile_idc == 0 && index > 0 {
                self.profile_idc = index;
            }
        }
        bits.skip(4 + 43 + 1)?;
        self.level_idc = bits.read(8)?;
        let mut present = Vec::new();
        for _ in 1..sub_layers {
            present.push((bits.flag()?, bits.flag()?));
        }
        if sub_layers > 1 {
            bits.skip(2 * (8 - usize::try_from(sub_layers - 1).ok()?))?;
        }
        for (profile, level) in present {
            if profile {
                bits.skip(PROFILE_BITS)?;
            }
            if level {
                bits.skip(8)?;
            }
        }
        Some(())
    }

    /// Chroma format, coded size, conformance window and bit depth.
    fn read_format(&mut self, bits: &mut BitReader<'_>) -> Option<()> {
        self.chroma_format_idc = bits.ue()?;
        if self.chroma_format_idc > 3 {
            return None;
        }
        if self.chroma_format_idc == 3 && bits.flag()? {
            self.chroma_format_idc = 0; // separate colour planes
        }
        self.width = bits.ue()?;
        self.height = bits.ue()?;
        let area = (u64::from(self.width) + 128) * (u64::from(self.height) + 128);
        if self.width == 0 || self.height == 0 || area >= u64::from(i32::MAX.unsigned_abs()) / 8 {
            return None;
        }
        if bits.flag()? {
            let format = usize::try_from(self.chroma_format_idc).ok()?;
            let (horizontal, vertical) = (SUB_WIDTH[format], SUB_HEIGHT[format]);
            for (side, multiplier) in [horizontal, horizontal, vertical, vertical]
                .into_iter()
                .enumerate()
            {
                self.window[side] = bits.ue()?.checked_mul(multiplier)?;
            }
        }
        self.bit_depth = bits.ue()? + 8;
        let chroma_depth = bits.ue()? + 8;
        if self.bit_depth > 16
            || chroma_depth > 16
            || (self.chroma_format_idc != 0 && chroma_depth != self.bit_depth)
            || !matches!(self.bit_depth, 8 | 9 | 10 | 12)
        {
            return None;
        }
        Some(())
    }
}

/// Decoded picture buffering for each sub-layer (or the highest only).
fn read_sub_layer_ordering(bits: &mut BitReader<'_>, sub_layers: u32) -> Option<()> {
    let start = if bits.flag()? { 0 } else { sub_layers - 1 };
    for _ in start..sub_layers {
        let buffering = bits.ue()?.checked_add(1)?;
        let reorder = bits.ue()?;
        bits.ue()?; // latency increase
        if buffering > MAX_DPB_SIZE || (reorder >= buffering && reorder > MAX_DPB_SIZE - 1) {
            return None;
        }
    }
    Some(())
}

/// Coding and transform block sizes, with ffmpeg's range checks.
fn read_block_sizes(bits: &mut BitReader<'_>, width: u32, height: u32) -> Option<()> {
    let min_cb = bits.ue()?.checked_add(3)?;
    let cb_diff = bits.ue()?;
    let min_tb = bits.ue()?.checked_add(2)?;
    let tb_diff = bits.ue()?;
    if !(3..=30).contains(&min_cb) || cb_diff > 30 || min_tb >= min_cb || tb_diff > 30 {
        return None;
    }
    let depth_inter = bits.ue()?;
    let depth_intra = bits.ue()?;
    let ctb = min_cb + cb_diff;
    let max_trafo = min_tb + tb_diff;
    let mask = (1_u32 << min_cb) - 1;
    if !(4..=6).contains(&ctb)
        || width & mask != 0
        || height & mask != 0
        || depth_inter > ctb - min_tb
        || depth_intra > ctb - min_tb
        || max_trafo > ctb.min(5)
    {
        return None;
    }
    Some(())
}

/// `scaling_list_data`: the lists are skipped.
fn skip_scaling_list_data(bits: &mut BitReader<'_>) -> Option<()> {
    for size in 0..4_u32 {
        let step = if size == 3 { 3 } else { 1 };
        for matrix in (0..6_u32).step_by(step) {
            if bits.flag()? {
                if size > 1 && !(-7..=247).contains(&bits.se()?) {
                    return None;
                }
                for _ in 0..(1_u32 << (4 + (size << 1))).min(64) {
                    bits.se()?;
                }
            } else {
                let delta = bits.ue()?.checked_mul(u32::try_from(step).ok()?)?;
                if matrix < delta {
                    return None;
                }
            }
        }
    }
    Some(())
}

/// `ff_hevc_decode_short_term_rps` for the SPS's sets; only each set's
/// picture count matters, for the next set's prediction.
fn skip_short_term_sets(bits: &mut BitReader<'_>) -> Option<()> {
    let count = bits.ue()?;
    if count > MAX_SHORT_TERM_SETS {
        return None;
    }
    let mut previous_pictures = 0_u32;
    for index in 0..count {
        let predicted = index > 0 && bits.flag()?;
        previous_pictures = if predicted {
            bits.skip(1)?; // delta sign
            if bits.ue()? >= 32_768 {
                return None;
            }
            let mut pictures = 0;
            for _ in 0..=previous_pictures {
                if bits.flag()? || bits.flag()? {
                    pictures += 1;
                }
            }
            if pictures >= 32 {
                return None;
            }
            pictures
        } else {
            let (negative, positive) = (bits.ue()?, bits.ue()?);
            if negative >= MAX_REFS || positive >= MAX_REFS {
                return None;
            }
            for _ in 0..negative + positive {
                if bits.ue()? >= 32_768 {
                    return None;
                }
                bits.skip(1)?; // used by the current picture
            }
            negative + positive
        };
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_zero_takes_the_first_compatible_profile() {
        // Space and tier 0, profile 0; compatibility flags 2 and 3; the
        // rest zero, then level 93.
        let mut data = [0_u8; 12];
        data[1] = 0b0011_0000;
        data[11] = 93;
        let mut bits = BitReader::new(&data);
        let mut sps = Sps::default();
        sps.read_profile_tier_level(&mut bits, 1).expect("ptl");
        assert_eq!((sps.profile_idc, sps.level_idc), (2, 93));
    }
}
