//! `PersonKind`: a person's part in an item.

use crate::name_enum::name_enum;

name_enum! {
    /// What a person did for an item (Jellyfin `PersonKind`).
    pub enum PersonKind {
        Unknown,
        Actor,
        Director,
        Composer,
        Writer,
        GuestStar,
        Producer,
        Conductor,
        Lyricist,
        Arranger,
        Engineer,
        Mixer,
        Remixer,
        Creator,
        Artist,
        AlbumArtist,
        Author,
        Illustrator,
        Penciller,
        Inker,
        Colorist,
        Letterer,
        CoverArtist,
        Editor,
        Translator,
    }
}
