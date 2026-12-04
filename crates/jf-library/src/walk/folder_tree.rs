//! `FolderTree`: the folders a walk listed and their entries.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use crate::walk::ScannedEntry;

/// Every folder a walk listed (the root and every folder below it that is
/// not ignored), with its entries sorted by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderTree {
    root: PathBuf,
    folders: HashMap<PathBuf, Vec<ScannedEntry>>,
}

impl FolderTree {
    pub(crate) fn new(root: PathBuf, folders: HashMap<PathBuf, Vec<ScannedEntry>>) -> Self {
        Self { root, folders }
    }

    /// The folder the walk started at.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The entries of `folder`, ignored ones included; empty for a folder
    /// the walk did not list.
    #[must_use]
    pub fn entries(&self, folder: &Path) -> &[ScannedEntry] {
        self.folders.get(folder).map_or(&[], Vec::as_slice)
    }

    /// The entries of `folder` the resolvers see (not ignored).
    pub fn resolvable(&self, folder: &Path) -> impl Iterator<Item = &ScannedEntry> {
        self.entries(folder).iter().filter(|entry| !entry.ignored)
    }

    /// Whether the walk listed `folder`.
    #[must_use]
    pub fn contains(&self, folder: &Path) -> bool {
        self.folders.contains_key(folder)
    }

    /// How many folders the walk listed.
    #[must_use]
    pub fn folder_count(&self) -> usize {
        self.folders.len()
    }
}
