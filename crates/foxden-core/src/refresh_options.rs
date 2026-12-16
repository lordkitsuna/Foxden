//! `RefreshOptions`: what a metadata refresh does (Jellyfin's
//! `MetadataRefreshOptions` as `ItemRefreshController` fills it).

use crate::name_enum::name_enum;

name_enum! {
    /// `MetadataRefreshMode`, in increasing strength (the order compares
    /// as Jellyfin compares the enum's values).
    pub enum MetadataRefreshMode {
        None,
        ValidationOnly,
        Default,
        FullRefresh,
    }
}

/// A refresh request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshOptions {
    pub metadata: MetadataRefreshMode,
    pub images: MetadataRefreshMode,
    /// `ReplaceAllMetadata` (and `RemoveOldMetadata`): the stored values
    /// give way to what the sources say, locked fields excepted.
    pub replace_all_metadata: bool,
    pub replace_all_images: bool,
}

impl Default for RefreshOptions {
    /// What `POST /Items/{id}/Refresh` does without parameters: nothing
    /// forced.
    fn default() -> Self {
        Self {
            metadata: MetadataRefreshMode::None,
            images: MetadataRefreshMode::None,
            replace_all_metadata: false,
            replace_all_images: false,
        }
    }
}
