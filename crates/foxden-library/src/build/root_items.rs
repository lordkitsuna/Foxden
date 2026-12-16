//! The folders above every library: Jellyfin's `AggregateFolder` (the
//! root, `<data>/root`), its `UserRootFolder` ("Media Folders",
//! `root/default`) and the library's `CollectionFolder`.

use foxden_core::Item;
use foxden_core::ItemKind;

use crate::build::BuildContext;
use crate::build::ScannedItem;

/// `UserRootFolder.BeforeMetadataRefresh`'s name for `default`.
const USER_ROOT_NAME: &str = "Media Folders";

/// The root, the user root and the library's collection folder, top
/// down. The collection folder keeps the library's id (ADR 0014).
#[must_use]
pub fn root_items(context: &BuildContext<'_>) -> [ScannedItem; 3] {
    let root_path = context.data_dir.join("root");
    let user_root_path = root_path.join("default");
    let mut root = folder(context, ItemKind::AggregateFolder, &root_path, "root");
    root.links.top_parent_id = None;
    let mut user_root = folder(
        context,
        ItemKind::UserRootFolder,
        &user_root_path,
        USER_ROOT_NAME,
    );
    user_root.links.parent_id = Some(root.id);
    user_root.links.top_parent_id = None;
    let library = context.library;
    let mut collection = folder(
        context,
        ItemKind::CollectionFolder,
        &user_root_path.join(&library.name),
        &library.name,
    );
    collection.id = library.id;
    collection.links.parent_id = Some(user_root.id);
    collection.links.top_parent_id = Some(library.id);
    let ancestors = vec![user_root.id, root.id];
    let user_root_ancestors = vec![root.id];
    [
        ScannedItem::new(root, Vec::new()),
        ScannedItem::new(user_root, user_root_ancestors),
        ScannedItem::new(collection, ancestors),
    ]
}

fn folder(context: &BuildContext<'_>, kind: ItemKind, path: &std::path::Path, name: &str) -> Item {
    context.new_item(kind, None, path, name)
}
