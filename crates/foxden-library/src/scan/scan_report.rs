//! `ScanReport`: what one library scan did.

use std::path::PathBuf;

use crate::scan::LibraryChanges;

/// What a scan did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Items found (root folders included).
    pub items: usize,
    /// Of those, the ones with a file (not folders).
    pub files: usize,
    /// Files probed in this scan (new or changed ones).
    pub probed: usize,
    /// Rows written (0 for an unchanged rescan).
    pub rows_written: u64,
    /// Stored items deleted because they are gone.
    pub removed: u64,
    /// Movies and series without any provider id.
    pub unmatched: usize,
    /// Media folders that could not be read or are empty, and folders
    /// below them that could not be read (removals were skipped).
    pub unreadable_folders: Vec<PathBuf>,
    /// The items added, changed and removed.
    pub changes: LibraryChanges,
}
