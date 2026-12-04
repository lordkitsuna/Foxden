//! `library_items`: every item of a library from its walked media
//! folders: the root folders, then what the library type's resolver
//! finds, with keys assigned.

use jf_core::LibraryType;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::key_assignment;
use crate::build::movie_items;
use crate::build::music_items;
use crate::build::root_items;
use crate::build::series_items;
use crate::resolve;
use crate::walk::FolderTree;

/// The library's items, roots first, parents before children. Libraries
/// of other types (and without a type) get only their folders for now.
#[must_use]
pub fn library_items(context: &BuildContext<'_>, media_folders: &[FolderTree]) -> Vec<ScannedItem> {
    let mut items: Vec<ScannedItem> = root_items::root_items(context).into();
    let library = items[2].clone();
    for tree in media_folders {
        let found = match context.library.library_type {
            Some(LibraryType::Movies) => {
                movie_items::movie_items(context, tree, &resolve::resolve_movies(tree), &library)
            }
            Some(LibraryType::TvShows) => {
                let season_zero = &context.library.options.season_zero_display_name;
                let series = resolve::resolve_series(tree, season_zero);
                series_items::series_items(context, tree, &series, &library)
            }
            Some(LibraryType::Music) => {
                music_items::music_items(context, tree, &resolve::resolve_music(tree), &library)
            }
            _ => Vec::new(),
        };
        items.extend(found);
    }
    key_assignment::assign_keys(&mut items, context);
    items
}
