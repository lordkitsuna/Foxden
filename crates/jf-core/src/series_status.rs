//! `SeriesStatus`: whether a series still airs.

use crate::name_enum::name_enum;

name_enum! {
    /// Airing status of a series (Jellyfin `SeriesStatus`).
    pub enum SeriesStatus {
        Continuing,
        Ended,
        Unreleased,
    }
}
