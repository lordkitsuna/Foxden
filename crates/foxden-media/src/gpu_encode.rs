//! `GpuEncode`: how a GPU transcode renders and encodes its video.

use foxden_gpu::CodecProfile;
use foxden_gpu::EncodeSettings;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::VideoColour;

/// A codec the GPU path encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuOutputCodec {
    H264,
    Hevc,
    Av1,
}

impl GpuOutputCodec {
    /// The profile it is encoded in: H.264 High, HEVC Main or AV1 Main
    /// (8-bit, as Jellyfin's own HEVC and AV1 encodes).
    #[must_use]
    pub fn profile(self) -> CodecProfile {
        match self {
            Self::H264 => CodecProfile::H264High,
            Self::Hevc => CodecProfile::HevcMain,
            Self::Av1 => CodecProfile::Av1Main,
        }
    }

    /// The codec name as Jellyfin writes it (`h264`, `hevc`, `av1`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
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
