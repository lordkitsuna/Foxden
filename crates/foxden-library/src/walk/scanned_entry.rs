//! `ScannedEntry`: one file or folder found by a walk.

use std::path::PathBuf;

use chrono::DateTime;
use chrono::Utc;

use crate::metadata::FolderEntry;

/// A directory entry with what the scanner needs to detect changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEntry {
    pub path: PathBuf,
    /// A folder, or a symbolic link to one.
    pub is_directory: bool,
    /// A regular file, or a symbolic link to one (not a folder, a broken
    /// link or a device).
    pub is_file: bool,
    /// Bytes (0 for folders).
    pub length: u64,
    /// Last write time, when the file system reports one.
    pub modified: Option<DateTime<Utc>>,
    /// Skipped by the resolver ignore rules (still listed: artwork
    /// lookups read ignored folders such as `extrafanart`).
    pub ignored: bool,
}

impl ScannedEntry {
    /// The entry as artwork discovery takes it.
    #[must_use]
    pub fn to_folder_entry(&self) -> FolderEntry {
        FolderEntry {
            path: self.path.clone(),
            is_directory: self.is_directory,
            length: self.length,
        }
    }

    /// The last path component (lossy for names that are not UTF-8).
    #[must_use]
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}
