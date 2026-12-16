//! `DecodedImage`: a decoder's output picture, lent to the libplacebo
//! stage.

use std::marker::PhantomData;

use crate::vulkan::placebo_stage::SourceImage;

/// The image holding one decoded picture (`H264Decoder::output_image`,
/// `HevcDecoder::output_image`), borrowed from its decoder so the picture
/// stays there while it is rendered.
pub struct DecodedImage<'decoder> {
    pub(crate) source: SourceImage,
    _decoder: PhantomData<&'decoder ()>,
}

impl DecodedImage<'_> {
    pub(crate) fn new(source: SourceImage) -> Self {
        Self {
            source,
            _decoder: PhantomData,
        }
    }
}
