//! Walking a library's media folders: listings with metadata, marked
//! with the resolver ignore rules.

mod folder_tree;
mod folder_walk;
mod scanned_entry;

pub use folder_tree::FolderTree;
pub use folder_walk::WalkOptions;
pub use folder_walk::walk;
pub use scanned_entry::ScannedEntry;
