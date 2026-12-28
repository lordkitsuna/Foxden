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
    /// Folders that could not be listed (below the root), or hold an entry
    /// that could not be looked up (the root too), sorted.
    unreadable: Vec<PathBuf>,
    /// The root held nothing when listed.
    root_empty: bool,
}

impl FolderTree {
    pub(crate) fn new(
        root: PathBuf,
        folders: HashMap<PathBuf, Vec<ScannedEntry>>,
        mut unreadable: Vec<PathBuf>,
        root_empty: bool,
    ) -> Self {
        unreadable.sort();
        Self {
            root,
            folders,
            unreadable,
            root_empty,
        }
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
        // Listings are sorted by path (the walk sorts them; `subtree` and
        // `without` keep the order).
        let entries = self.entries(parent);
        let found = entries.binary_search_by(|entry| entry.path.as_path().cmp(path));
        found.ok().map(|index| &entries[index])
    }

    /// The files the walk listed in `folder` (regular files and links to
    /// them, ignored ones included), or `None` when it did not list it.
    #[must_use]
    pub fn files(&self, folder: &Path) -> Option<Vec<String>> {
        let entries = self.folders.get(folder)?;
        let mut files = Vec::new();
        for entry in entries {
            if entry.is_file {
                files.push(entry.path.to_string_lossy().into_owned());
            }
        }
        Some(files)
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

    /// The folders below the root that could not be listed (they are in
    /// the tree as empty), and the folders, the root included, holding an
    /// entry that could not be looked up (it is there as neither a file
    /// nor a folder): files in them may be missing from the tree.
    #[must_use]
    pub fn unreadable(&self) -> &[PathBuf] {
        &self.unreadable
    }

    /// Whether the root held nothing when the walk listed it, counting
    /// the entries a walk limited to some of them left out (a media folder
    /// that is empty is usually a share not mounted).
    #[must_use]
    pub fn root_was_empty(&self) -> bool {
        self.root_empty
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
            root_empty: self.entries(root).is_empty(),
            root: root.to_path_buf(),
            folders,
            unreadable: self
                .unreadable
                .iter()
                .filter(|folder| folder.starts_with(root))
                .cloned()
                .collect(),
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
            unreadable: self
                .unreadable
                .iter()
                .filter(|folder| !removed(folder))
                .cloned()
                .collect(),
            root_empty: self.root_empty,
        }
    }
}
