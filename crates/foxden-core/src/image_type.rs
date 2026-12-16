//! `ImageType`: the kinds of item images.

use crate::name_enum::name_enum;

name_enum! {
    /// An item image kind (Jellyfin `ImageType`).
    pub enum ImageType {
        Primary,
        Art,
        Backdrop,
        Banner,
        Logo,
        Thumb,
        Disc,
        Box,
        Screenshot,
        Menu,
        Chapter,
        BoxRear,
        Profile,
    }
}

impl ImageType {
    /// `BaseItem.AllowsMultipleImages`: backdrops, screenshots and chapter
    /// images come in numbered lists; the others one per item.
    #[must_use]
    pub const fn allows_multiple(self) -> bool {
        matches!(self, Self::Backdrop | Self::Screenshot | Self::Chapter)
    }
}
