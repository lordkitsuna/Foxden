//! `SourceDecoder`: the GPU decoder for a `SourceStream`'s pictures.

use foxden_gpu::Av1Decoder;
use foxden_gpu::DecodedImage;
use foxden_gpu::GpuError;
use foxden_gpu::H264Decoder;
use foxden_gpu::HevcDecoder;
use foxden_gpu::VideoDevice;
use foxden_gpu::Vp9Decoder;
use foxden_gpu::h264::DpbSlot;

use crate::source_stream::SourcePicture;

/// An H.264, HEVC, AV1 or VP9 decoder for one sequence.
pub(crate) enum SourceDecoder<'device> {
    H264(H264Decoder<'device>),
    Hevc(HevcDecoder<'device>),
    Av1(Av1Decoder<'device>),
    Vp9(Vp9Decoder<'device>),
}

impl<'device> SourceDecoder<'device> {
    /// `previous` if it fits `picture`'s sequence, else a new decoder
    /// (made after `previous` is gone).
    pub(crate) fn for_picture(
        previous: Option<Self>,
        device: &'device VideoDevice,
        picture: &SourcePicture,
        slot_count: usize,
    ) -> Result<Self, GpuError> {
        if let Some(previous) = previous {
            let fits = match (&previous, picture) {
                (Self::H264(decoder), SourcePicture::H264(picture)) => {
                    decoder.fits(picture, slot_count)
                }
                (Self::Hevc(decoder), SourcePicture::Hevc(picture)) => {
                    decoder.fits(picture, slot_count)
                }
                (Self::Av1(decoder), SourcePicture::Av1(picture)) => {
                    decoder.fits(picture, slot_count)
                }
                (Self::Vp9(decoder), SourcePicture::Vp9(picture)) => {
                    decoder.fits(picture, slot_count)
                }
                _ => false,
            };
            if fits {
                return Ok(previous);
            }
        }
        Ok(match picture {
            SourcePicture::H264(picture) => {
                Self::H264(H264Decoder::new(device, picture, slot_count)?)
            }
            SourcePicture::Hevc(picture) => {
                Self::Hevc(HevcDecoder::new(device, picture, slot_count)?)
            }
            SourcePicture::Av1(picture) => Self::Av1(Av1Decoder::new(device, picture, slot_count)?),
            SourcePicture::Vp9(picture) => Self::Vp9(Vp9Decoder::new(device, picture, slot_count)?),
        })
    }

    /// Decodes `picture`, which must be of this decoder's codec.
    pub(crate) fn decode(&mut self, picture: &SourcePicture) -> Result<(), GpuError> {
        match (self, picture) {
            (Self::H264(decoder), SourcePicture::H264(picture)) => decoder.decode(picture),
            (Self::Hevc(decoder), SourcePicture::Hevc(picture)) => decoder.decode(picture),
            (Self::Av1(decoder), SourcePicture::Av1(picture)) => decoder.decode(picture),
            (Self::Vp9(decoder), SourcePicture::Vp9(picture)) => decoder.decode(picture),
            _ => Err(GpuError::InvalidPicture(
                "a picture of another codec".to_owned(),
            )),
        }
    }

    pub(crate) fn output_image(&self, slot: DpbSlot) -> Result<DecodedImage<'_>, GpuError> {
        match self {
            Self::H264(decoder) => decoder.output_image(slot),
            Self::Hevc(decoder) => decoder.output_image(slot),
            Self::Av1(decoder) => decoder.output_image(slot),
            Self::Vp9(decoder) => decoder.output_image(slot),
        }
    }
}
