//! `MediaStreamType`: what a media stream carries.

use crate::name_enum::name_enum;

name_enum! {
    /// The kind of a media stream (Jellyfin `MediaStreamType`).
    pub enum MediaStreamType {
        Audio,
        Video,
        Subtitle,
        EmbeddedImage,
        Data,
        Lyric,
    }
}
