//! One-time import of a Jellyfin 10.11 installation (ADR 0059): its
//! program data folder (`data/jellyfin.db`, the config XML,
//! `root/default`, the metadata folder) into an empty jellyfin-rs
//! database, keeping Jellyfin's ids.

pub mod import_error;
pub mod jellyfin_libraries;
pub mod jellyfin_source;
pub mod migration_history;
pub mod path_map;
pub mod source_report;

pub use import_error::ImportError;
pub use jellyfin_libraries::JellyfinLibraries;
pub use jellyfin_source::JellyfinSource;
pub use jellyfin_source::SourceFolders;
pub use jellyfin_source::SourceOptions;
pub use path_map::PathMap;
pub use path_map::PathMapping;
pub use source_report::SourceReport;
