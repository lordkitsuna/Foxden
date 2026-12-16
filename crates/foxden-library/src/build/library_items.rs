//! `library_items`: every item of a library from its walked media
//! folders: the root folders, then what the library type's resolver
//! finds, with keys assigned.

use std::path::PathBuf;

use foxden_core::ItemKind;
use foxden_core::LibraryType;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::content_type_override;
use crate::build::home_video_items;
use crate::build::key_assignment;
use crate::build::movie_items;
use crate::build::music_items;
use crate::build::playlist_file_items;
use crate::build::root_items;
use crate::build::series_items;
use crate::resolve;
use crate::walk::FolderTree;

/// The library's items, roots first, parents before children. A walked
/// tree is resolved as the library's type, except for folders whose
/// content type was set (`partition`). Types without a resolver here yet
/// (and untyped libraries) get only their root folders for now.
#[must_use]
pub fn library_items(context: &BuildContext<'_>, media_folders: &[FolderTree]) -> Vec<ScannedItem> {
    let mut items: Vec<ScannedItem> = root_items::root_items(context).into();
    let library = items[2].clone();
    // A library without a type is a mixed one, as in Jellyfin (which
    // stores "mixed" as no type).
    let library_type = context.library.library_type.or(Some(LibraryType::Mixed));
    for tree in media_folders {
        if context.content_types.is_empty() {
            items.extend(resolve(context, tree, library_type, &library));
            continue;
        }
        for part in content_type_override::partition(tree, library_type, context.content_types) {
            items.extend(resolve(context, &part.tree, part.library_type, &library));
        }
    }
    key_assignment::assign_keys(&mut items, context);
    items
}

/// The items `library_type`'s resolver finds in `tree`.
fn resolve(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    library_type: Option<LibraryType>,
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    match library_type {
        Some(LibraryType::Movies) => {
            let movies = resolve::resolve_movies(tree);
            movie_items::movie_items(context, tree, &movies, library, ItemKind::Movie)
        }
        Some(LibraryType::HomeVideos) => {
            let found = resolve::resolve_home_videos(tree);
            home_video_items::home_video_items(context, tree, &found, library)
        }
        Some(LibraryType::MusicVideos) => {
            let videos = resolve::resolve_music_videos(tree);
            movie_items::movie_items(context, tree, &videos, library, ItemKind::MusicVideo)
        }
        Some(LibraryType::Mixed) => {
            let season_zero = &context.library.options.season_zero_display_name;
            let series = resolve::resolve_mixed_series(tree, season_zero);
            let folders: Vec<PathBuf> = series.iter().map(|found| found.path.clone()).collect();
            let movies = resolve::resolve_movies(&tree.without(&folders));
            let mut items = series_items::series_items(context, tree, &series, library);
            items.extend(movie_items::movie_items(
                context,
                tree,
                &movies,
                library,
                ItemKind::Movie,
            ));
            with_playlists(context, tree, items, library)
        }
        Some(LibraryType::TvShows) => {
            let season_zero = &context.library.options.season_zero_display_name;
            let series = resolve::resolve_series(tree, season_zero);
            series_items::series_items(context, tree, &series, library)
        }
        Some(LibraryType::Music) => {
            let items =
                music_items::music_items(context, tree, &resolve::resolve_music(tree), library);
            with_playlists(context, tree, items, library)
        }
        _ => Vec::new(),
    }
}

/// `items` and the playlists of the playlist files beside them (music
/// and mixed libraries, as Jellyfin's `PlaylistResolver`).
fn with_playlists(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    mut items: Vec<ScannedItem>,
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let files = resolve::playlist_files(tree);
    let playlists =
        playlist_file_items::playlist_file_items(context, tree, &files, &items, library);
    items.extend(playlists);
    items
}
