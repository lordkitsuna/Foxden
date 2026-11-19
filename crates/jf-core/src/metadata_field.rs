//! `MetadataField`: a field a user locked against metadata refreshes.

use crate::name_enum::name_enum;

name_enum! {
    /// A lockable metadata field (Jellyfin `MetadataField`).
    pub enum MetadataField {
        Cast,
        Genres,
        ProductionLocations,
        Studios,
        Tags,
        Name,
        Overview,
        Runtime,
        OfficialRating,
    }
}
