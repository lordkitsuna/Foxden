//! `Overlay`: an [`OverlayImage`] placed on a rendered frame.

use crate::vulkan::overlay_image::OverlayImage;

/// Where an overlay image is drawn on the target, in its pixels (the
/// image scaled to fit).
#[derive(Debug, Clone, Copy)]
pub struct Overlay<'image> {
    pub image: &'image OverlayImage<'image>,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}
