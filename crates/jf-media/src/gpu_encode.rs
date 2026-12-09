//! `GpuEncode`: how a GPU transcode renders and encodes its video.

use jf_gpu::CodecProfile;
use jf_gpu::EncodeSettings;
use jf_gpu::ToneMapAlgorithm;
use jf_gpu::VideoColour;

/// A codec the GPU path encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuOutputCodec {
    H264,
    Hevc,
}

impl GpuOutputCodec {
    /// The profile it is encoded in: H.264 High, HEVC Main (8-bit, as
    /// Jellyfin's own HEVC encodes).
    #[must_use]
    pub fn profile(self) -> CodecProfile {
        match self {
            Self::H264 => CodecProfile::H264High,
            Self::Hevc => CodecProfile::HevcMain,
        }
    }

    /// The codec name as Jellyfin writes it (`h264`, `hevc`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }
}

/// The encode, and what the stage needs to render the source for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuEncode {
    /// The output codec.
    pub codec: GpuOutputCodec,
    /// The encode; its colours are the output's.
    pub settings: EncodeSettings,
    /// The source video's colours.
    pub source_colour: VideoColour,
    /// How HDR sources are brought into SDR.
    pub tone_mapping: ToneMapAlgorithm,
}
