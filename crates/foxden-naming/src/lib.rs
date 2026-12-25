//! File layout as Sonarr/Radarr/Lidarr write it (L1): file kinds, sidecar
//! names, extras, season and disc folders, and a small no-NFO fallback
//! parser (ADR 0003, docs/arr-layout.md). Pure functions on names; no IO.

mod disc_folder;
mod episode_file_name;
pub mod extensions;
pub mod external_path_parser;
pub mod extras;
mod provider_id;
mod season_folder;
mod title_year;
pub mod versions;

pub use disc_folder::disc_folder_number;
pub use disc_folder::is_disc_folder;
pub use episode_file_name::EpisodeFileName;
pub use episode_file_name::EpisodeNumbering;
pub use external_path_parser::ExternalFile;
pub use external_path_parser::ExternalFlags;
pub use external_path_parser::ExternalKind;
pub use provider_id::Provider;
pub use provider_id::ProviderId;
pub use season_folder::season_folder_number;
pub use title_year::TitleYear;
