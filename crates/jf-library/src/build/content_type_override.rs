//! `ContentTypeOverride`: a folder whose content type the metadata editor
//! set (`ServerConfiguration.ContentTypes`, `POST
//! /Items/{itemId}/ContentType`). A scan resolves a walked tree in parts:
//! each folder with an override, and everything below it, is resolved as
//! that type; a media folder inside an override path takes its type as a
//! whole (`GetContentTypeOverride(path, inherit: true)`); the innermost
//! override wins.

use std::path::Path;
use std::path::PathBuf;

use jf_core::LibraryType;

use crate::walk::FolderTree;

/// Jellyfin's `CollectionType` names (`Enum.TryParse`, case-sensitive).
const COLLECTION_TYPES: [&str; 13] = [
    "unknown",
    "movies",
    "tvshows",
    "music",
    "musicvideos",
    "trailers",
    "homevideos",
    "boxsets",
    "books",
    "photos",
    "livetv",
    "playlists",
    "folders",
];

/// One folder's content type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentTypeOverride {
    pub path: PathBuf,
    /// The type's resolver; none for a type without one here yet (its
    /// folders then hold no items, as an untyped library's).
    pub library_type: Option<LibraryType>,
}

impl ContentTypeOverride {
    /// From a `ContentTypes` pair: none when the name is blank or the
    /// value is not a collection type (Jellyfin ignores those).
    #[must_use]
    pub fn from_pair(name: &str, value: &str) -> Option<Self> {
        let name = name.trim_end_matches('/');
        if name.trim().is_empty() || !COLLECTION_TYPES.contains(&value) {
            return None;
        }
        let library_type = LibraryType::ALL
            .iter()
            .copied()
            .find(|library_type| library_type.as_str() == value);
        Some(Self {
            path: PathBuf::from(name),
            library_type,
        })
    }
}

/// A part of a walked tree and the type it is resolved as.
#[derive(Debug)]
pub struct TreePart {
    pub library_type: Option<LibraryType>,
    pub tree: FolderTree,
}

/// `tree` in parts: the tree without its overridden folders, as
/// `library_type` (or the innermost override containing its root), then
/// each overridden folder's part, recursively.
#[must_use]
pub fn partition(
    tree: &FolderTree,
    library_type: Option<LibraryType>,
    overrides: &[ContentTypeOverride],
) -> Vec<TreePart> {
    let root_type =
        containing(tree.root(), overrides).map_or(library_type, |found| found.library_type);
    let mut inner: Vec<&Path> = Vec::new();
    for folder in tree.folders() {
        if folder != tree.root() && overrides.iter().any(|found| found.path == folder) {
            inner.push(folder);
        }
    }
    let topmost: Vec<PathBuf> = inner
        .iter()
        .filter(|folder| {
            !inner
                .iter()
                .any(|other| other != *folder && folder.starts_with(other))
        })
        .map(|folder| folder.to_path_buf())
        .collect();
    if topmost.is_empty() {
        return vec![TreePart {
            library_type: root_type,
            tree: tree.clone(),
        }];
    }
    let mut parts = vec![TreePart {
        library_type: root_type,
        tree: tree.without(&topmost),
    }];
    for folder in &topmost {
        parts.extend(partition(&tree.subtree(folder), root_type, overrides));
    }
    parts
}

/// The innermost override at or above `path`.
fn containing<'a>(
    path: &Path,
    overrides: &'a [ContentTypeOverride],
) -> Option<&'a ContentTypeOverride> {
    overrides
        .iter()
        .filter(|found| path.starts_with(&found.path))
        .max_by_key(|found| found.path.components().count())
}
