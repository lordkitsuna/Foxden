//! Items for the movies of a movies library, with their extras.

use jf_core::ItemKind;
use jf_core::MediaType;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::artwork;
use crate::build::extra_items;
use crate::metadata::ImageOwner;
use crate::metadata::ImageOwnerKind;
use crate::resolve::ResolvedMovie;
use crate::walk::FolderTree;

/// A `Movie` per resolved movie (child of `library`), then its extras.
#[must_use]
pub fn movie_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    movies: &[ResolvedMovie],
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let mut items = Vec::new();
    for movie in movies {
        let mut item = context.new_item(
            ItemKind::Movie,
            tree.entry(&movie.path),
            &movie.path,
            &movie.name,
        );
        item.media_type = Some(MediaType::Video);
        item.links.parent_id = Some(library.item.id);
        item.dates.production_year = movie.production_year;
        item.file = Some(tree.file_data(&movie.path));
        let image_owner = ImageOwner {
            kind: ImageOwnerKind::Movie,
            path: &movie.path,
            in_mixed_folder: movie.folder.is_none(),
            season: None,
        };
        let folder = movie
            .folder
            .as_deref()
            .or_else(|| movie.path.parent())
            .unwrap_or(&movie.path);
        item.images = artwork::artwork(tree, &image_owner, folder);
        let owner = item.id;
        let mut scanned = ScannedItem::new(item, library.child_ancestors());
        scanned.item.provider_ids = movie.provider_ids.clone();
        scanned.nfo.clone_from(&movie.nfo);
        items.push(scanned);
        items.extend(extra_items::extra_items(
            context,
            tree,
            &movie.extras,
            owner,
        ));
    }
    items
}
