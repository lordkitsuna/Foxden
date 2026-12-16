//! Items for extras (trailers, featurettes, theme songs, ...).

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_naming::extensions;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::resolve::ResolvedExtra;
use crate::walk::FolderTree;

/// Extras owned by `owner`: `Video` or `Audio` items with no parent.
#[must_use]
pub fn extra_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    extras: &[ResolvedExtra],
    owner: ItemId,
) -> Vec<ScannedItem> {
    let mut items = Vec::new();
    for extra in extras {
        let name = extra
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_audio = extensions::is_audio(&name);
        let (kind, media_type) = if is_audio {
            (ItemKind::Audio, MediaType::Audio)
        } else {
            (ItemKind::Video, MediaType::Video)
        };
        let mut item = context.new_item(
            kind,
            tree.entry(&extra.path),
            &extra.path,
            extensions::stem(&name),
        );
        item.media_type = Some(media_type);
        item.extra_type = Some(extra.extra_type);
        item.links.owner_id = Some(owner);
        item.file = Some(tree.file_data(&extra.path));
        items.push(ScannedItem::new(item, Vec::new()));
    }
    items
}
