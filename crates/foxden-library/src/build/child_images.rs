//! `primary_from_children`: a folder without a primary image shows a
//! child's, as Jellyfin's `FolderImageProvider` and
//! `MusicAlbumImageProvider` pick it: the first item below the folder
//! with a local primary image, files before folders, then by sort name;
//! an album looks at its tracks only. Collections, playlists and library
//! folders are left to collages; Jellyfin copies the picture into the
//! folder's metadata, here the folder points at the same file
//! (`ImageSource::Child`), chosen again by every scan.

use std::collections::HashMap;

use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_db::ItemAncestors;

use crate::build::ScannedItem;

/// Gives each folder of the scan without a primary image its child's.
pub fn primary_from_children(items: &mut [ScannedItem]) {
    let chosen = {
        let found: Vec<Placed<'_>> = items
            .iter()
            .map(|scanned| Placed {
                item: &scanned.item,
                ancestors: &scanned.ancestors,
            })
            .collect();
        choose(&found)
    };
    for (position, image) in chosen {
        items[position].item.images.push(image);
    }
}

/// `primary_from_children` for stored items and their ancestors (the
/// importer's, so that a first scan finds the same images).
pub fn primary_from_children_of(items: &mut [Item], ancestors: &[ItemAncestors]) {
    let by_item: HashMap<ItemId, &[ItemId]> = ancestors
        .iter()
        .map(|row| (row.item, row.ancestors.as_slice()))
        .collect();
    let chosen = {
        let found: Vec<Placed<'_>> = items
            .iter()
            .map(|item| Placed {
                item,
                ancestors: by_item.get(&item.id).copied().unwrap_or_default(),
            })
            .collect();
        choose(&found)
    };
    for (position, image) in chosen {
        items[position].images.push(image);
    }
}

/// An item and the folders above it.
struct Placed<'a> {
    item: &'a Item,
    ancestors: &'a [ItemId],
}

/// The child image each folder takes, by position.
fn choose(items: &[Placed<'_>]) -> Vec<(usize, ItemImage)> {
    let mut descendants: HashMap<ItemId, Vec<usize>> = HashMap::new();
    for (position, placed) in items.iter().enumerate() {
        if local_primary(placed.item).is_none() {
            continue;
        }
        for ancestor in placed.ancestors {
            descendants.entry(*ancestor).or_default().push(position);
        }
    }
    let mut chosen = Vec::new();
    for (position, placed) in items.iter().enumerate() {
        let folder = placed.item;
        if !takes_child_images(folder.kind)
            || folder
                .images
                .iter()
                .any(|image| image.kind == ImageType::Primary)
        {
            continue;
        }
        let Some(candidates) = descendants.get(&folder.id) else {
            continue;
        };
        let mut best: Option<(&Item, &ItemImage)> = None;
        for &candidate in candidates {
            let child = items[candidate].item;
            if folder.kind == ItemKind::MusicAlbum && child.is_folder {
                continue;
            }
            let Some(image) = local_primary(child) else {
                continue;
            };
            let hidden = folder
                .hidden_images
                .iter()
                .any(|hidden| hidden.hides(ImageType::Primary, &image.path));
            if hidden {
                continue;
            }
            if best.is_none_or(|(current, _)| order_key(child) < order_key(current)) {
                best = Some((child, image));
            }
        }
        if let Some((_, image)) = best {
            let mut image = image.clone();
            image.source = ImageSource::Child;
            chosen.push((position, image));
        }
    }
    chosen
}

/// Files before folders, then by sort name (`IsFolder`, `SortName`).
fn order_key(item: &Item) -> (bool, &str) {
    (item.is_folder, item.names.sort_name.as_str())
}

/// The kinds this applies to: Jellyfin's `ICustomMetadataProvider<T>`
/// is invariant, so `FolderImageProvider` runs for plain folders only
/// (not series, seasons or artists, whose metadata services ask for
/// their own type) and `MusicAlbumImageProvider` for albums.
fn takes_child_images(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Folder | ItemKind::MusicAlbum)
}

/// The item's primary image when it is a local file with an extension
/// (`CreateSingleImage`); a child's own child image is not passed on.
fn local_primary(item: &Item) -> Option<&ItemImage> {
    item.images.iter().find(|image| {
        image.kind == ImageType::Primary
            && image.source != ImageSource::Child
            && !image.path.starts_with("http://")
            && !image.path.starts_with("https://")
            && std::path::Path::new(&image.path).extension().is_some()
    })
}
