//! Library folders, resolvers, item tree, scanner, user data (L3).

pub mod build;
pub mod ignore;
pub mod metadata;
pub mod resolve;
pub mod walk;

mod library_error;
mod virtual_folders;

pub use library_error::LibraryError;
pub use virtual_folders::VirtualFolders;
pub use virtual_folders::valid_file_name;
