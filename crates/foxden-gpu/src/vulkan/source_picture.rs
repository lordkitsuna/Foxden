//! `SourcePicture`: a decoded picture as the stage renders it.

use crate::film_grain::FilmGrain;
use crate::nv12_frame::VisibleRect;
use crate::picture_colour::PictureColour;
use crate::vulkan::decoded_image::DecodedImage;

/// The decoded image, its part to show, its colour and the film grain to
/// add.
#[derive(Clone, Copy)]
pub struct SourcePicture<'picture> {
    pub image: &'picture DecodedImage<'picture>,
    pub visible: VisibleRect,
    pub colour: PictureColour,
    pub film_grain: Option<&'picture FilmGrain>,
}

impl<'picture> SourcePicture<'picture> {
    /// The `visible` part of `image` in `colour`, without film grain.
    #[must_use]
    pub fn new(
        image: &'picture DecodedImage<'picture>,
        visible: VisibleRect,
        colour: PictureColour,
    ) -> Self {
        Self {
            image,
            visible,
            colour,
            film_grain: None,
        }
    }
}
