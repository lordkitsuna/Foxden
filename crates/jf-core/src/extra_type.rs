//! `ExtraType`: what kind of extra a file is (trailer, featurette, ...).

/// Kind of extra content, mirroring `MediaBrowser.Model.Entities.ExtraType`
/// (same variants and order).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
