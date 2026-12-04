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
