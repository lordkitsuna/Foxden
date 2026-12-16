//! `playlist_file_items`: the playlists of a library's playlist files
//! (`resolve::playlist_files`), each a child of the nearest folder,
//! artist or album item above it, else of the library. Their entries are
//! linked after the scan (`scan::link_playlist_files`).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_naming::extensions;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::walk::FolderTree;

/// The playlist items for `files`, given the library's other `items`.
#[must_use]
pub fn playlist_file_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    files: &[PathBuf],
    items: &[ScannedItem],
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let folders: HashMap<&Path, &ScannedItem> = items
        .iter()
        .filter(|scanned| {
            matches!(
                scanned.item.kind,
                ItemKind::Folder | ItemKind::MusicArtist | ItemKind::MusicAlbum
            )
        })
        .filter_map(|scanned| Some((Path::new(scanned.item.path.as_deref()?), scanned)))
        .collect();
    let mut playlists = Vec::new();
    for file in files {
        let parent = file
            .ancestors()
            .skip(1)
            .find_map(|folder| folders.get(folder).copied())
            .unwrap_or(library);
        let file_name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = extensions::stem(&file_name);
        let mut item = context.new_item(ItemKind::Playlist, tree.entry(file), file, name);
        item.links.parent_id = Some(parent.item.id);
        item.media_type = Some(MediaType::Audio);
        playlists.push(ScannedItem::new(item, parent.child_ancestors()));
    }
    playlists
}
