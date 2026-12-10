//! One-time import of a Jellyfin 10.11 installation (ADR 0059): its
//! program data folder (`data/jellyfin.db`, the config XML,
//! `root/default`, the metadata folder) into an empty jellyfin-rs
//! database, keeping Jellyfin's ids.

mod activity_rows;
mod device_rows;
mod display_preference_rows;
pub mod file_copy;
mod image_rows;
pub mod import_error;
mod item_ids;
mod item_rows;
pub mod jellyfin_import;
pub mod jellyfin_libraries;
pub mod jellyfin_source;
mod list_rows;
mod media_rows;
pub mod migration_history;
pub mod path_map;
mod source_item;
pub mod source_report;
mod source_values;
mod trickplay_files;
mod user_data_rows;
mod user_rows;

pub use file_copy::FileCopy;
pub use import_error::ImportError;
pub use jellyfin_import::ImportTarget;
pub use jellyfin_import::ImportedRows;
pub use jellyfin_import::JellyfinImport;
pub use jellyfin_libraries::JellyfinLibraries;
pub use jellyfin_source::JellyfinSource;
pub use jellyfin_source::SourceFolders;
pub use jellyfin_source::SourceOptions;
pub use path_map::PathMap;
pub use path_map::PathMapping;
pub use source_report::SourceReport;
