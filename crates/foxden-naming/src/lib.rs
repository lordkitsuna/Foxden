//! File layout as Sonarr/Radarr/Lidarr write it (L1): file kinds, sidecar
//! pairing, extras, and a small no-NFO fallback parser (ADR 0003,
//! docs/arr-layout.md). Pure functions on names; no IO.

mod disc_folder;
mod episode_file_name;
pub mod extensions;
pub mod external_path_parser;
pub mod extras;
mod folder_sidecar;
mod image_kind;
mod provider_id;
mod season_folder;
mod season_ref;
mod subtitle_sidecar;
mod title_year;
mod video_sidecar;

pub use disc_folder::disc_folder_number;
pub use disc_folder::is_disc_folder;
pub use episode_file_name::EpisodeFileName;
pub use episode_file_name::EpisodeNumbering;
pub use external_path_parser::ExternalFile;
pub use external_path_parser::ExternalFlags;
pub use external_path_parser::ExternalKind;
pub use folder_sidecar::FolderSidecar;
pub use image_kind::ImageKind;
pub use image_kind::UnknownImageKind;
pub use provider_id::Provider;
pub use provider_id::ProviderId;
pub use season_folder::season_folder_number;
pub use season_ref::SeasonRef;
pub use subtitle_sidecar::SubtitleSidecar;
pub use subtitle_sidecar::SubtitleTag;
pub use subtitle_sidecar::UnknownSubtitleTag;
pub use title_year::TitleYear;
pub use video_sidecar::OwnedSidecar;
pub use video_sidecar::VideoSidecar;
