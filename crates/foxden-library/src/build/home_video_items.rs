//! Items for a home videos library: `Folder` items for its folders and a
//! `Video` per video file, each a child of its folder or the library.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemKind;
use foxden_core::MediaType;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::artwork;
use crate::build::series_items;
use crate::metadata::ImageOwner;
use crate::metadata::ImageOwnerKind;
use crate::resolve::ResolvedHomeVideos;
use crate::walk::FolderTree;

/// The folders, then the videos, of `found`.
#[must_use]
pub fn home_video_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    found: &ResolvedHomeVideos,
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let mut items: Vec<ScannedItem> = Vec::new();
    let mut folders: HashMap<&PathBuf, usize> = HashMap::new();
    for folder in &found.folders {
        let parent = parent_of(folder.parent.as_ref(), &folders, &items, library);
        let mut item = context.new_item(
            ItemKind::Folder,
            tree.entry(&folder.path),
            &folder.path,
            &folder.name,
        );
        item.links.parent_id = Some(parent.item.id);
        let owner = series_items::folder_owner(ImageOwnerKind::Folder, &folder.path);
        item.images = artwork::artwork(tree, &owner, &folder.path);
        let scanned = ScannedItem::new(item, parent.child_ancestors());
        folders.insert(&folder.path, items.len());
        items.push(scanned);
    }
    let mut videos = Vec::new();
    for video in &found.videos {
        let parent = parent_of(video.parent.as_ref(), &folders, &items, library);
        let mut item = context.new_item(
            ItemKind::Video,
            tree.entry(&video.path),
            &video.path,
            &video.name,
        );
        item.media_type = Some(MediaType::Video);
        item.links.parent_id = Some(parent.item.id);
        item.file = Some(tree.file_data(&video.path));
        let owner = ImageOwner {
            kind: ImageOwnerKind::Video,
            path: &video.path,
            in_mixed_folder: true,
            season: None,
        };
        let folder = video.path.parent().unwrap_or(Path::new(""));
        item.images = artwork::artwork(tree, &owner, folder);
        let mut scanned = ScannedItem::new(item, parent.child_ancestors());
        scanned.nfo.clone_from(&video.nfo);
        videos.push(scanned);
    }
    items.extend(videos);
    items
}

/// The built folder at `path`, else the library.
fn parent_of<'a>(
    path: Option<&PathBuf>,
    folders: &HashMap<&PathBuf, usize>,
    items: &'a [ScannedItem],
    library: &'a ScannedItem,
) -> &'a ScannedItem {
    path.and_then(|path| folders.get(path))
        .map_or(library, |&index| &items[index])
}
