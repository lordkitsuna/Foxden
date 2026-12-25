//! Items for a movie's or an episode's other versions (ADR 0080).

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_naming::extensions;
use foxden_naming::versions;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::walk::FolderTree;

/// The versions of `owner` (whose main file is `main`), one per file of
/// `files`: `Video` items owned by it with no parent and no extra type,
/// as Jellyfin keeps its local alternate versions, each named after its
/// file's ending
/// (`2160p` for `Movie (2020) - 2160p.mkv`) and probed as a file of its
/// own. They take no metadata or images: those are the main item's.
#[must_use]
pub fn version_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    main: &Path,
    files: &[PathBuf],
    owner: ItemId,
) -> Vec<ScannedItem> {
    let main_name = file_name(main);
    let main_stem = extensions::stem(&main_name);
    let mut items = Vec::new();
    for path in files {
        let name = file_name(path);
        let stem = extensions::stem(&name);
        let version = versions::version_name(main_stem, stem).unwrap_or(stem);
        let mut item = context.new_item(ItemKind::Video, tree.entry(path), path, version);
        item.media_type = Some(MediaType::Video);
        item.links.owner_id = Some(owner);
        item.file = Some(tree.file_data(path));
        items.push(ScannedItem::new(item, Vec::new()));
    }
    items
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
