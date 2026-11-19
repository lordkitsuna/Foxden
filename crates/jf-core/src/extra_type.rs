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
