//! The local artwork of scanned items (`LocalImageProvider`,
//! `EpisodeLocalImageProvider`), from the walked folders.

use std::path::Path;

use foxden_core::ItemImage;

use crate::metadata;
use crate::metadata::FolderEntry;
use crate::metadata::ImageOwner;
use crate::metadata::LocalImage;
use crate::walk::FolderTree;

/// The images of `owner`, whose image files are in `folder`.
#[must_use]
pub fn artwork(tree: &FolderTree, owner: &ImageOwner<'_>, folder: &Path) -> Vec<ItemImage> {
    let entries = folder_entries(tree, folder);
    let extrafanart = folder_entries(tree, &folder.join("extrafanart"));
    item_images(tree, metadata::local_images(owner, &entries, &extrafanart))
}

/// The images of the episode at `path`: beside it, then in its folder's
/// `metadata` subfolder.
#[must_use]
pub fn episode_artwork(tree: &FolderTree, path: &Path) -> Vec<ItemImage> {
    let Some(folder) = path.parent() else {
        return Vec::new();
    };
    let entries = folder_entries(tree, folder);
    let metadata_entries = folder_entries(tree, &folder.join("metadata"));
    item_images(
        tree,
        metadata::episode_images(path, &entries, &metadata_entries),
    )
}

/// The entries of `folder` as the walk listed them (all, ignored ones
/// too).
#[must_use]
pub fn folder_entries(tree: &FolderTree, folder: &Path) -> Vec<FolderEntry> {
    tree.entries(folder)
        .iter()
        .map(crate::walk::ScannedEntry::to_folder_entry)
        .collect()
}

/// The found images with their files' write times.
fn item_images(tree: &FolderTree, found: Vec<LocalImage>) -> Vec<ItemImage> {
    let mut images = Vec::with_capacity(found.len());
    for image in found {
        let modified = tree.entry(&image.path).and_then(|entry| entry.modified);
        let path = image.path.to_string_lossy().into_owned();
        images.push(ItemImage::new(image.kind, path, modified));
    }
    images
}
