//! `Video3DFormat`: the 3D layout of a video.

use crate::name_enum::name_enum;

name_enum! {
    /// The 3D layout of a video (Jellyfin `Video3DFormat`).
    pub enum Video3DFormat {
        HalfSideBySide,
        FullSideBySide,
        FullTopAndBottom,
        HalfTopAndBottom,
        MVC,
    }
}
