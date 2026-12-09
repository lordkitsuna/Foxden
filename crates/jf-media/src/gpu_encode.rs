//! `GpuEncode`: how a GPU transcode renders and encodes its video.

use jf_gpu::H264EncodeSettings;
use jf_gpu::ToneMapAlgorithm;
use jf_gpu::VideoColour;

/// The encode, and what the stage needs to render the source for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuEncode {
    /// The encode; its colours are the output's.
    pub settings: H264EncodeSettings,
    /// The source video's colours.
    pub source_colour: VideoColour,
    /// How HDR sources are brought into SDR.
    pub tone_mapping: ToneMapAlgorithm,
}
