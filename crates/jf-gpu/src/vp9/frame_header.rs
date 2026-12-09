//! `FrameHeader`: a VP9 frame's uncompressed header (6.2), with the
//! values carried over from earlier frames filled in.

/// `color_config()`: as the frame codes it, or as it carries over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourConfig {
    /// 8, 10 or 12.
    pub bit_depth: u8,
    /// `color_space` (0 unknown, 1 BT.601, 2 BT.709, ..., 7 sRGB).
    pub colour_space: u8,
    /// `color_range`: full range.
    pub full_range: bool,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
}

impl Default for ColourConfig {
    /// Profile 0's intra-only frames: 8-bit BT.601 4:2:0 (7.2).
    fn default() -> Self {
        Self {
            bit_depth: 8,
            colour_space: 1,
            full_range: false,
            subsampling_x: true,
            subsampling_y: true,
        }
    }
}

/// `loop_filter_params()`, with the deltas in effect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoopFilter {
    pub level: u8,
    pub sharpness: u8,
    pub delta_enabled: bool,
    /// Whether this frame sent deltas.
    pub delta_update: bool,
    /// By reference frame (`INTRA_FRAME`, `LAST_FRAME`, `GOLDEN_FRAME`,
    /// `ALTREF_FRAME`).
    pub ref_deltas: [i8; 4],
    pub mode_deltas: [i8; 2],
}

/// `quantization_params()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quantization {
    pub base_q_idx: u8,
    pub delta_q_y_dc: i8,
    pub delta_q_uv_dc: i8,
    pub delta_q_uv_ac: i8,
}

/// `segmentation_params()`, with the features in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the flags of VP9's segmentation_params()"
)]
pub struct Segmentation {
    pub enabled: bool,
    pub update_map: bool,
    pub temporal_update: bool,
    pub update_data: bool,
    pub abs_or_delta_update: bool,
    /// 255 where not coded.
    pub tree_probs: [u8; 7],
    /// 255 where not coded.
    pub pred_probs: [u8; 3],
    /// By segment, then feature (`SEG_LVL_ALT_Q`, `SEG_LVL_ALT_L`,
    /// `SEG_LVL_REF_FRAME`, `SEG_LVL_SKIP`).
    pub feature_enabled: [[bool; 4]; 8],
    pub feature_data: [[i16; 4]; 8],
}

impl Default for Segmentation {
    fn default() -> Self {
        Self {
            enabled: false,
            update_map: false,
            temporal_update: false,
            update_data: false,
            abs_or_delta_update: false,
            tree_probs: [255; 7],
            pred_probs: [255; 3],
            feature_enabled: [[false; 4]; 8],
            feature_data: [[0; 4]; 8],
        }
    }
}

/// `interpolation_filter`, numbered as Vulkan's
/// `StdVideoVP9InterpolationFilter` (not as coded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpolationFilter {
    EightTap = 0,
    Smooth = 1,
    Sharp = 2,
    Bilinear = 3,
    /// Chosen per block.
    Switchable = 4,
}

/// How a frame is coded and shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// A key frame: intra, refreshes every slot.
    Key,
    /// An intra-only frame (not a key frame).
    IntraOnly,
    /// An inter frame.
    Inter,
}

/// One frame's uncompressed header.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the flags of VP9's uncompressed_header()"
)]
pub struct FrameHeader {
    /// 0 to 3.
    pub profile: u8,
    /// Set for a frame that only shows slot `frame_to_show_map_idx`; the
    /// fields below it then hold defaults or carried-over values.
    pub show_existing_frame: bool,
    pub frame_to_show_map_idx: u8,
    pub kind: FrameKind,
    pub show_frame: bool,
    pub error_resilient_mode: bool,
    pub reset_frame_context: u8,
    pub refresh_frame_flags: u8,
    /// The slots of `LAST_FRAME`, `GOLDEN_FRAME` and `ALTREF_FRAME`.
    pub ref_frame_idx: [u8; 3],
    /// `ref_frame_sign_bias` of `LAST_FRAME`, `GOLDEN_FRAME` and
    /// `ALTREF_FRAME`.
    pub ref_frame_sign_bias: [bool; 3],
    pub allow_high_precision_mv: bool,
    pub interpolation_filter: InterpolationFilter,
    pub refresh_frame_context: bool,
    pub frame_parallel_decoding_mode: bool,
    /// 0 for intra and error resilient frames (`setup_past_independence`).
    pub frame_context_idx: u8,
    pub colour: ColourConfig,
    pub width: u32,
    pub height: u32,
    pub render_width: u32,
    pub render_height: u32,
    pub loop_filter: LoopFilter,
    pub quantization: Quantization,
    pub segmentation: Segmentation,
    pub tile_cols_log2: u8,
    pub tile_rows_log2: u8,
    /// The uncompressed header's length in bytes.
    pub uncompressed_header_size: u32,
    /// `header_size_in_bytes`: the compressed header's length.
    pub compressed_header_size: u32,
}

impl FrameHeader {
    /// A key or intra-only frame.
    pub fn is_intra(&self) -> bool {
        self.kind != FrameKind::Inter
    }
}
