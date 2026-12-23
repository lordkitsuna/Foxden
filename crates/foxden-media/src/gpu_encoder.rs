//! `GpuEncoder`: the GPU encoder of a transcode's output codec.

use foxden_gpu::Av1Encoder;
use foxden_gpu::EncodeSettings;
use foxden_gpu::EncodedFrame;
use foxden_gpu::GpuError;
use foxden_gpu::H264Encoder;
use foxden_gpu::HevcEncoder;
use foxden_gpu::PictureKind;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::VideoDevice;

use crate::encoded_av1;
use crate::encoded_h264;
use crate::encoded_hevc;
use crate::gpu_encode::GpuOutputCodec;

/// The GPU encoder of a transcode's output codec, with its codec's MP4
/// framing.
pub enum GpuEncoder<'device> {
    /// H.264 High.
    H264(H264Encoder<'device>),
    /// HEVC Main.
    Hevc(HevcEncoder<'device>),
    /// AV1 Main.
    Av1(Av1Encoder<'device>),
}

impl<'device> GpuEncoder<'device> {
    /// An encoder of `codec` for `settings`.
    ///
    /// # Errors
    /// The device does not take the encode.
    pub fn new(
        device: &'device VideoDevice,
        codec: GpuOutputCodec,
        settings: &EncodeSettings,
    ) -> Result<Self, GpuError> {
        Ok(match codec {
            GpuOutputCodec::H264 => Self::H264(H264Encoder::new(device, settings)?),
            GpuOutputCodec::Hevc => Self::Hevc(HevcEncoder::new(device, settings)?),
            GpuOutputCodec::Av1 => Self::Av1(Av1Encoder::new(device, settings)?),
        })
    }

    /// The encode quality levels the device offers (at least 1).
    #[must_use]
    pub fn quality_levels(&self) -> u32 {
        match self {
            Self::H264(encoder) => encoder.quality_levels(),
            Self::Hevc(encoder) => encoder.quality_levels(),
            Self::Av1(encoder) => encoder.quality_levels(),
        }
    }

    /// The MP4 codec configuration record (`avcC`, `hvcC` or `av1C`) of
    /// the parameter sets or sequence header; `None` if the driver wrote
    /// incomplete ones.
    #[must_use]
    pub fn codec_config(&self) -> Option<Vec<u8>> {
        match self {
            Self::H264(encoder) => encoded_h264::avc_config(encoder.header()),
            Self::Hevc(encoder) => encoded_hevc::hvc_config(encoder.header()),
            Self::Av1(encoder) => encoded_av1::av1_config(encoder.header()),
        }
    }

    /// An encoded picture as an MP4 sample (H.264 and HEVC:
    /// length-prefixed, without parameter sets; AV1: without temporal
    /// delimiters).
    #[must_use]
    pub fn sample(&self, picture: &EncodedFrame) -> Vec<u8> {
        match self {
            Self::H264(_) => encoded_h264::length_prefixed(&picture.data),
            Self::Hevc(_) => encoded_hevc::length_prefixed(&picture.data),
            Self::Av1(_) => encoded_av1::sample(&picture.data),
        }
    }

    /// A picture of the encoder's size to render into.
    ///
    /// # Errors
    /// A Vulkan call fails.
    pub fn new_frame<'stage>(
        &self,
        stage: &'stage PlaceboStage<'_>,
    ) -> Result<ScaledFrame<'stage>, GpuError> {
        match self {
            Self::H264(encoder) => stage.new_h264_frame(encoder),
            Self::Hevc(encoder) => stage.new_hevc_frame(encoder),
            Self::Av1(encoder) => stage.new_av1_frame(encoder),
        }
    }

    /// Encodes the picture rendered into `frame` as `kind` allows.
    ///
    /// # Errors
    /// As the codec's encoder.
    pub fn encode(
        &mut self,
        frame: &mut ScaledFrame<'_>,
        kind: PictureKind,
    ) -> Result<EncodedFrame, GpuError> {
        match self {
            Self::H264(encoder) => encoder.encode(frame, kind),
            Self::Hevc(encoder) => encoder.encode(frame, kind),
            Self::Av1(encoder) => encoder.encode(frame, kind),
        }
    }
}
