//! `ContentTypeOverride`: a folder whose content type the metadata editor
//! set (`ServerConfiguration.ContentTypes`, `POST
//! /Items/{itemId}/ContentType`). A scan resolves a walked tree in parts:
//! each folder with an override, and everything below it, is resolved as
//! that type; a media folder inside an override path takes its type as a
//! whole (`GetContentTypeOverride(path, inherit: true)`); the innermost
//! override wins.

use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::LibraryType;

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
    /// The type's resolver; none for a type without one here (its
    /// folders then hold no items).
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

/// A part of a walked tree and the type it is resolved as: the walked
/// tree itself (borrowed) when no override splits it.
#[derive(Debug)]
pub struct TreePart<'a> {
    pub library_type: Option<LibraryType>,
    pub tree: Cow<'a, FolderTree>,
}

/// `tree` in parts: the tree without its overridden folders, as
/// `library_type` (or the innermost override containing its root), then
/// each overridden folder's part, recursively.
#[must_use]
pub fn partition<'a>(
    tree: &'a FolderTree,
    library_type: Option<LibraryType>,
    overrides: &[ContentTypeOverride],
) -> Vec<TreePart<'a>> {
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
            tree: Cow::Borrowed(tree),
        }];
    }
    let mut parts = vec![TreePart {
        library_type: root_type,
        tree: Cow::Owned(tree.without(&topmost)),
    }];
    for folder in &topmost {
        let subtree = tree.subtree(folder);
        for part in partition(&subtree, root_type, overrides) {
            parts.push(TreePart {
                library_type: part.library_type,
                tree: Cow::Owned(part.tree.into_owned()),
            });
        }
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

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::path::PathBuf;

    use foxden_core::LibraryType;

    use super::ContentTypeOverride;
    use crate::walk::FolderTree;

    #[test]
    fn a_tree_no_override_splits_is_not_copied() {
        let root = PathBuf::from("/media/movies");
        let folders = HashMap::from([(root.clone(), Vec::new()), (root.join("Heat"), Vec::new())]);
        let tree = FolderTree::new(root.clone(), folders, Vec::new(), false);
        let elsewhere = [ContentTypeOverride {
            path: PathBuf::from("/media/shows/Show"),
            library_type: Some(LibraryType::TvShows),
        }];
        let parts = super::partition(&tree, Some(LibraryType::Movies), &elsewhere);
        assert_eq!(parts.len(), 1, "one part");
        assert!(matches!(parts[0].tree, Cow::Borrowed(_)), "borrowed");
        assert_eq!(parts[0].library_type, Some(LibraryType::Movies));
        let inside = [ContentTypeOverride {
            path: root.join("Heat"),
            library_type: Some(LibraryType::TvShows),
        }];
        let parts = super::partition(&tree, Some(LibraryType::Movies), &inside);
        assert_eq!(parts.len(), 2, "the rest and the overridden folder");
        assert_eq!(parts[1].library_type, Some(LibraryType::TvShows));
        assert_eq!(parts[1].tree.root(), root.join("Heat").as_path());
        assert!(
            !parts[0].tree.contains(&root.join("Heat")),
            "cut from the rest"
        );
    }
}
