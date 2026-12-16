//! `FolderTree`: the folders a walk listed and their entries.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::FileData;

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

    /// The entry for `path`, as listed in its parent folder.
    #[must_use]
    pub fn entry(&self, path: &Path) -> Option<&ScannedEntry> {
        let parent = path.parent()?;
        self.entries(parent).iter().find(|entry| entry.path == path)
    }

    /// Size and write time of the file at `path`, as the walk saw it.
    #[must_use]
    pub fn file_data(&self, path: &Path) -> FileData {
        let entry = self.entry(path);
        FileData {
            size: entry.and_then(|entry| i64::try_from(entry.length).ok()),
            file_modified: entry.and_then(|entry| entry.modified),
            ..FileData::default()
        }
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

    /// The folders the walk listed, in no order.
    pub fn folders(&self) -> impl Iterator<Item = &Path> {
        self.folders.keys().map(PathBuf::as_path)
    }

    /// The part of the tree at and below `root`, rooted there.
    #[must_use]
    pub fn subtree(&self, root: &Path) -> Self {
        let mut folders = HashMap::new();
        for (folder, entries) in &self.folders {
            if folder.starts_with(root) {
                folders.insert(folder.clone(), entries.clone());
            }
        }
        Self {
            root: root.to_path_buf(),
            folders,
        }
    }

    /// The tree without the folders at and below each of `cut`, and
    /// without their entries in their parents' listings, so resolvers do
    /// not see them.
    #[must_use]
    pub fn without(&self, cut: &[PathBuf]) -> Self {
        let removed = |path: &Path| cut.iter().any(|root| path.starts_with(root));
        let mut folders = HashMap::new();
        for (folder, entries) in &self.folders {
            if removed(folder) {
                continue;
            }
            let kept: Vec<ScannedEntry> = entries
                .iter()
                .filter(|entry| !removed(&entry.path))
                .cloned()
                .collect();
            folders.insert(folder.clone(), kept);
        }
        Self {
            root: self.root.clone(),
            folders,
        }
    }
}
