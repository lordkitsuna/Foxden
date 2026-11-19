//! `MediaType`: what an item plays as.

use crate::name_enum::name_enum;

name_enum! {
    /// The media kind of an item (Jellyfin `MediaType`).
    pub enum MediaType {
        Unknown,
        Video,
        Audio,
        Photo,
        Book,
    }
}
