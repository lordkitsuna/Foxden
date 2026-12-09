//! `HeaderParser`: reads VP9 uncompressed headers (6.2, 7.2) and keeps
//! what carries over from frame to frame.

use crate::decode_error::DecodeError;
use crate::vp9::bit_reader::BitReader;
use crate::vp9::frame_header::ColourConfig;
use crate::vp9::frame_header::FrameHeader;
use crate::vp9::frame_header::FrameKind;
use crate::vp9::frame_header::InterpolationFilter;
use crate::vp9::frame_header::LoopFilter;
use crate::vp9::frame_header::Quantization;
use crate::vp9::frame_header::Segmentation;

/// `frame_marker`.
const FRAME_MARKER: u16 = 2;
/// `frame_sync_code`.
const SYNC_CODE: [u8; 3] = [0x49, 0x83, 0x42];
/// `CS_RGB`.
const SRGB: u8 = 7;
/// `literal_to_type`: the filter each coded value names.
const LITERAL_TO_FILTER: [InterpolationFilter; 4] = [
    InterpolationFilter::Smooth,
    InterpolationFilter::EightTap,
    InterpolationFilter::Sharp,
    InterpolationFilter::Bilinear,
];
/// Bits of each segmentation feature's value, and whether it is signed.
const FEATURE_BITS: [u32; 4] = [8, 6, 2, 0];
const FEATURE_SIGNED: [bool; 4] = [true, true, false, false];
/// `MIN_TILE_WIDTH_B64`, `MAX_TILE_WIDTH_B64`.
const MIN_TILE_WIDTH: u32 = 4;
const MAX_TILE_WIDTH: u32 = 64;

/// A reference slot's frame size (0 by 0 while empty).
#[derive(Debug, Clone, Copy, Default)]
struct FrameSize {
    width: u32,
    height: u32,
}

/// The header state that outlives a frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct HeaderParser {
    colour: ColourConfig,
    /// `RefFrameWidth`, `RefFrameHeight` of each slot.
    reference_sizes: [FrameSize; 8],
    loop_filter: LoopFilter,
    segmentation: Segmentation,
}

impl HeaderParser {
    /// Reads the uncompressed header of `frame` (one frame, not a
    /// superframe) and updates the carried-over state.
    pub(crate) fn parse(&mut self, frame: &[u8]) -> Result<FrameHeader, DecodeError> {
        let mut reader = BitReader::new(frame);
        if reader.read(2)? != FRAME_MARKER {
            return Err(invalid("no VP9 frame marker"));
        }
        let profile_low = reader.read_byte(1)?;
        let profile = (reader.read_byte(1)? << 1) | profile_low;
        if profile == 3 && reader.flag()? {
            return Err(invalid("reserved bit set after profile 3"));
        }
        let mut header = self.new_header(profile, reader.flag()?);
        if header.show_existing_frame {
            header.frame_to_show_map_idx = reader.read_byte(3)?;
            return Ok(header);
        }
        let key_frame = !reader.flag()?;
        header.show_frame = reader.flag()?;
        header.error_resilient_mode = reader.flag()?;
        if key_frame {
            header.kind = FrameKind::Key;
            sync_code(&mut reader)?;
            self.colour_config(&mut reader, profile)?;
            header.refresh_frame_flags = 0xFF;
            frame_size(&mut reader, &mut header)?;
        } else {
            self.non_key_frame(&mut reader, &mut header)?;
        }
        header.colour = self.colour;
        if !header.error_resilient_mode {
            header.refresh_frame_context = reader.flag()?;
            header.frame_parallel_decoding_mode = reader.flag()?;
        }
        header.frame_context_idx = reader.read_byte(2)?;
        if header.is_intra() || header.error_resilient_mode {
            self.setup_past_independence();
            header.frame_context_idx = 0;
        }
        self.loop_filter_params(&mut reader)?;
        header.loop_filter = self.loop_filter;
        header.quantization = quantization_params(&mut reader)?;
        self.segmentation_params(&mut reader)?;
        header.segmentation = self.segmentation;
        tile_info(&mut reader, &mut header)?;
        header.compressed_header_size = u32::from(reader.read(16)?);
        if header.compressed_header_size == 0 {
            return Err(invalid("a VP9 frame without a compressed header"));
        }
        header.uncompressed_header_size = u32::try_from(reader.bytes_read()).unwrap_or(u32::MAX);
        let frame_size = FrameSize {
            width: header.width,
            height: header.height,
        };
        for (index, size) in self.reference_sizes.iter_mut().enumerate() {
            if header.refresh_frame_flags & (1 << index) != 0 {
                *size = frame_size;
            }
        }
        Ok(header)
    }

    /// A header with the carried-over values, the rest at defaults.
    fn new_header(&self, profile: u8, show_existing_frame: bool) -> FrameHeader {
        FrameHeader {
            profile,
            show_existing_frame,
            frame_to_show_map_idx: 0,
            kind: FrameKind::Inter,
            show_frame: true,
            error_resilient_mode: false,
            reset_frame_context: 0,
            refresh_frame_flags: 0,
            ref_frame_idx: [0; 3],
            ref_frame_sign_bias: [false; 3],
            allow_high_precision_mv: false,
            interpolation_filter: InterpolationFilter::EightTap,
            refresh_frame_context: false,
            frame_parallel_decoding_mode: true,
            frame_context_idx: 0,
            colour: self.colour,
            width: 0,
            height: 0,
            render_width: 0,
            render_height: 0,
            loop_filter: self.loop_filter,
            quantization: Quantization::default(),
            segmentation: self.segmentation,
            tile_cols_log2: 0,
            tile_rows_log2: 0,
            uncompressed_header_size: 0,
            compressed_header_size: 0,
        }
    }

    /// The part of a non-key frame's header between
    /// `error_resilient_mode` and `refresh_frame_context`.
    fn non_key_frame(
        &mut self,
        reader: &mut BitReader<'_>,
        header: &mut FrameHeader,
    ) -> Result<(), DecodeError> {
        let intra_only = !header.show_frame && reader.flag()?;
        if !header.error_resilient_mode {
            header.reset_frame_context = reader.read_byte(2)?;
        }
        if intra_only {
            header.kind = FrameKind::IntraOnly;
            sync_code(reader)?;
            if header.profile > 0 {
                self.colour_config(reader, header.profile)?;
            } else {
                self.colour = ColourConfig::default();
            }
            header.refresh_frame_flags = reader.read_byte(8)?;
            frame_size(reader, header)?;
        } else {
            header.refresh_frame_flags = reader.read_byte(8)?;
            for index in 0..3 {
                header.ref_frame_idx[index] = reader.read_byte(3)?;
                header.ref_frame_sign_bias[index] = reader.flag()?;
            }
            self.frame_size_with_refs(reader, header)?;
            header.allow_high_precision_mv = reader.flag()?;
            header.interpolation_filter = if reader.flag()? {
                InterpolationFilter::Switchable
            } else {
                LITERAL_TO_FILTER[usize::from(reader.read_byte(2)?)]
            };
        }
        Ok(())
    }

    fn colour_config(
        &mut self,
        reader: &mut BitReader<'_>,
        profile: u8,
    ) -> Result<(), DecodeError> {
        let mut colour = ColourConfig {
            bit_depth: 8,
            ..ColourConfig::default()
        };
        if profile >= 2 {
            colour.bit_depth = if reader.flag()? { 12 } else { 10 };
        }
        colour.colour_space = reader.read_byte(3)?;
        if colour.colour_space == SRGB {
            colour.full_range = true;
            if profile == 1 || profile == 3 {
                colour.subsampling_x = false;
                colour.subsampling_y = false;
                if reader.flag()? {
                    return Err(invalid("reserved bit set in the colour config"));
                }
            } else {
                return Err(invalid("sRGB in a 4:2:0 VP9 profile"));
            }
        } else {
            colour.full_range = reader.flag()?;
            if profile == 1 || profile == 3 {
                colour.subsampling_x = reader.flag()?;
                colour.subsampling_y = reader.flag()?;
                if reader.flag()? {
                    return Err(invalid("reserved bit set in the colour config"));
                }
            }
        }
        self.colour = colour;
        Ok(())
    }

    fn frame_size_with_refs(
        &self,
        reader: &mut BitReader<'_>,
        header: &mut FrameHeader,
    ) -> Result<(), DecodeError> {
        for index in header.ref_frame_idx {
            if reader.flag()? {
                // An empty slot gives 0 by 0: the stream drops such a
                // frame before its first key frame and fails on it after.
                let size = self.reference_sizes[usize::from(index)];
                header.width = size.width;
                header.height = size.height;
                return render_size(reader, header);
            }
        }
        frame_size(reader, header)
    }

    /// `setup_past_independence`'s header part (the probabilities are the
    /// decoder's).
    fn setup_past_independence(&mut self) {
        self.segmentation.feature_enabled = [[false; 4]; 8];
        self.segmentation.feature_data = [[0; 4]; 8];
        self.segmentation.abs_or_delta_update = false;
        self.loop_filter.delta_enabled = true;
        self.loop_filter.ref_deltas = [1, 0, -1, -1];
        self.loop_filter.mode_deltas = [0, 0];
    }

    fn loop_filter_params(&mut self, reader: &mut BitReader<'_>) -> Result<(), DecodeError> {
        let filter = &mut self.loop_filter;
        filter.level = reader.read_byte(6)?;
        filter.sharpness = reader.read_byte(3)?;
        filter.delta_enabled = reader.flag()?;
        filter.delta_update = false;
        if filter.delta_enabled {
            filter.delta_update = reader.flag()?;
            if filter.delta_update {
                for delta in &mut filter.ref_deltas {
                    if reader.flag()? {
                        *delta = small(reader.read_signed(6)?);
                    }
                }
                for delta in &mut filter.mode_deltas {
                    if reader.flag()? {
                        *delta = small(reader.read_signed(6)?);
                    }
                }
            }
        }
        Ok(())
    }

    fn segmentation_params(&mut self, reader: &mut BitReader<'_>) -> Result<(), DecodeError> {
        let segmentation = &mut self.segmentation;
        segmentation.enabled = reader.flag()?;
        segmentation.update_map = false;
        segmentation.temporal_update = false;
        segmentation.update_data = false;
        segmentation.tree_probs = [255; 7];
        segmentation.pred_probs = [255; 3];
        if !segmentation.enabled {
            return Ok(());
        }
        segmentation.update_map = reader.flag()?;
        if segmentation.update_map {
            for probability in &mut segmentation.tree_probs {
                *probability = read_probability(reader)?;
            }
            segmentation.temporal_update = reader.flag()?;
            if segmentation.temporal_update {
                for probability in &mut segmentation.pred_probs {
                    *probability = read_probability(reader)?;
                }
            }
        }
        segmentation.update_data = reader.flag()?;
        if segmentation.update_data {
            segmentation.abs_or_delta_update = reader.flag()?;
            for segment in 0..8 {
                for feature in 0..4 {
                    let enabled = reader.flag()?;
                    let mut value = 0;
                    if enabled {
                        value =
                            i16::try_from(reader.read(FEATURE_BITS[feature])?).unwrap_or(i16::MAX);
                        if FEATURE_SIGNED[feature] && reader.flag()? {
                            value = -value;
                        }
                    }
                    segmentation.feature_enabled[segment][feature] = enabled;
                    segmentation.feature_data[segment][feature] = value;
                }
            }
        }
        Ok(())
    }
}

fn sync_code(reader: &mut BitReader<'_>) -> Result<(), DecodeError> {
    for byte in SYNC_CODE {
        if reader.read_byte(8)? != byte {
            return Err(invalid("a wrong VP9 sync code"));
        }
    }
    Ok(())
}

fn frame_size(reader: &mut BitReader<'_>, header: &mut FrameHeader) -> Result<(), DecodeError> {
    header.width = u32::from(reader.read(16)?) + 1;
    header.height = u32::from(reader.read(16)?) + 1;
    render_size(reader, header)
}

fn render_size(reader: &mut BitReader<'_>, header: &mut FrameHeader) -> Result<(), DecodeError> {
    if reader.flag()? {
        header.render_width = u32::from(reader.read(16)?) + 1;
        header.render_height = u32::from(reader.read(16)?) + 1;
    } else {
        header.render_width = header.width;
        header.render_height = header.height;
    }
    Ok(())
}

fn quantization_params(reader: &mut BitReader<'_>) -> Result<Quantization, DecodeError> {
    let base_q_idx = reader.read_byte(8)?;
    let mut delta = || -> Result<i8, DecodeError> {
        Ok(if reader.flag()? {
            small(reader.read_signed(4)?)
        } else {
            0
        })
    };
    Ok(Quantization {
        base_q_idx,
        delta_q_y_dc: delta()?,
        delta_q_uv_dc: delta()?,
        delta_q_uv_ac: delta()?,
    })
}

fn tile_info(reader: &mut BitReader<'_>, header: &mut FrameHeader) -> Result<(), DecodeError> {
    let mi_cols = header.width.div_ceil(8);
    let superblock_cols = mi_cols.div_ceil(8);
    let mut min_log2 = 0;
    while (MAX_TILE_WIDTH << min_log2) < superblock_cols {
        min_log2 += 1;
    }
    let mut max_log2 = 1;
    while (superblock_cols >> max_log2) >= MIN_TILE_WIDTH {
        max_log2 += 1;
    }
    max_log2 -= 1;
    let mut cols_log2 = min_log2;
    while cols_log2 < max_log2 && reader.flag()? {
        cols_log2 += 1;
    }
    header.tile_cols_log2 = u8::try_from(cols_log2).unwrap_or(u8::MAX);
    header.tile_rows_log2 = if reader.flag()? {
        1 + u8::from(reader.flag()?)
    } else {
        0
    };
    Ok(())
}

fn read_probability(reader: &mut BitReader<'_>) -> Result<u8, DecodeError> {
    if reader.flag()? {
        reader.read_byte(8)
    } else {
        Ok(255)
    }
}

/// A delta of at most 6 bits and its sign.
fn small(value: i16) -> i8 {
    i8::try_from(value).unwrap_or_default()
}

fn invalid(message: &str) -> DecodeError {
    DecodeError::InvalidStream(message.to_owned())
}
