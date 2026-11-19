//! File layout as Sonarr/Radarr/Lidarr write it (L1): file kinds, sidecar
//! pairing, extras, and a small no-NFO fallback parser (ADR 0003,
//! docs/arr-layout.md). Pure functions on names; no IO.

pub mod extensions;
pub mod extras;
mod folder_sidecar;
mod image_kind;
mod season_ref;
mod subtitle_sidecar;
mod video_sidecar;

pub use folder_sidecar::FolderSidecar;
pub use image_kind::ImageKind;
pub use image_kind::UnknownImageKind;
pub use season_ref::SeasonRef;
pub use subtitle_sidecar::SubtitleSidecar;
pub use subtitle_sidecar::SubtitleTag;
pub use subtitle_sidecar::UnknownSubtitleTag;
pub use video_sidecar::OwnedSidecar;
pub use video_sidecar::VideoSidecar;
