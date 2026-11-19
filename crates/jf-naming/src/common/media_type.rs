//! `MediaType`: the media kind a naming rule applies to.

/// Media kind of a naming rule (`Emby.Naming.Common.MediaType`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaType {
    #[default]
    Audio,
    Photo,
    Video,
}
