//! Library folders, resolvers, item tree, scanner, user data (L3).

pub mod build;
mod collection_items;
mod collections_library;
mod cpu_work;
pub mod folder_overlap;
pub mod ignore;
mod io_permits;
pub mod metadata;
pub mod resolve;
pub mod scan;
pub mod series;
pub mod trickplay_placement;
pub mod walk;

mod library_error;
mod owned_library;
mod row_library_settings;
mod virtual_folders;

pub use collection_items::add_to_collection;
pub use collection_items::create_collection;
pub use collections_library::collections_library;
pub use collections_library::collections_path;
pub use foxden_core::valid_file_name;
pub use io_permits::IoPermits;
pub use library_error::LibraryError;
pub use owned_library::create_owned_library;
pub use owned_library::delete_owned_library;
pub use row_library_settings::RowLibrarySettings;
pub use virtual_folders::VirtualFolders;
