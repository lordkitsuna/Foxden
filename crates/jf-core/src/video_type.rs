//! `VideoType`: how a video item is stored.

use crate::name_enum::name_enum;

name_enum! {
    /// How a video item is stored (Jellyfin `VideoType`).
    pub enum VideoType {
        VideoFile,
        Iso,
        Dvd,
        BluRay,
    }
}
