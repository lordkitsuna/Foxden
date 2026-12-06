//! Library folders, resolvers, item tree, scanner, user data (L3).

pub mod build;
mod collections_library;
pub mod ignore;
pub mod metadata;
pub mod resolve;
pub mod scan;
pub mod walk;

mod library_error;
mod virtual_folders;

pub use collections_library::CollectionsSettings;
pub use collections_library::collections_library;
pub use collections_library::collections_path;
pub use jf_core::valid_file_name;
pub use library_error::LibraryError;
pub use virtual_folders::VirtualFolders;
