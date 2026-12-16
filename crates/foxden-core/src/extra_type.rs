//! `ExtraType`: what kind of extra a file is (trailer, featurette, ...).

use crate::name_enum::name_enum;

name_enum! {
    /// Kind of extra content, mirroring `MediaBrowser.Model.Entities.ExtraType`
    /// (same variants and order).
    #[derive(Default)]
    pub enum ExtraType {
        #[default]
        Unknown,
        Clip,
        Trailer,
        BehindTheScenes,
        DeletedScene,
        Interview,
        Scene,
        Sample,
        ThemeSong,
        ThemeVideo,
        Featurette,
        Short,
    }
}

impl ExtraType {
    /// Shown among an item's special features (`BaseItem.DisplayExtraTypes`):
    /// everything but trailers, theme songs and theme videos.
    #[must_use]
    pub const fn is_special_feature(self) -> bool {
        !matches!(self, Self::Trailer | Self::ThemeSong | Self::ThemeVideo)
    }
}
