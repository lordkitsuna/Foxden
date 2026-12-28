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
    /// `BaseItem.AllowsMultipleImages`: backdrops and chapter images come
    /// in numbered lists; the others (screenshots too) one per item.
    #[must_use]
    pub const fn allows_multiple(self) -> bool {
        matches!(self, Self::Backdrop | Self::Chapter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_backdrops_and_chapters_are_lists() {
        let mut multiple: Vec<ImageType> = Vec::new();
        for kind in ImageType::ALL {
            if kind.allows_multiple() {
                multiple.push(*kind);
            }
        }
        assert_eq!(
            multiple,
            [ImageType::Backdrop, ImageType::Chapter],
            "BaseItem.AllowsMultipleImages"
        );
    }
}
