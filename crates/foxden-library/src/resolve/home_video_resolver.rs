//! `resolve_home_videos`: a home videos library's media folder as
//! Jellyfin's `MovieResolver` and `FolderResolver` see it there: every
//! video file is a `Video` named after its file (`parseName` false), in
//! a mixed folder; every other folder is a browsable `Folder`. Photos
//! are not scanned (ADR 0068), so folders without a video below them are
//! left out; so are extras folders, and extras and samples among the
//! files, which Jellyfin's resolver skips too.

use std::path::Path;

use foxden_naming::extensions;
use foxden_naming::extras;

use crate::resolve::HomeVideo;
use crate::resolve::HomeVideoFolder;
use crate::resolve::ResolvedHomeVideos;
use crate::resolve::folder_files;
use crate::resolve::movie_resolver;
use crate::walk::FolderTree;

/// The folders and videos of the walked media folder, parents first.
#[must_use]
pub fn resolve_home_videos(tree: &FolderTree) -> ResolvedHomeVideos {
    let mut found = ResolvedHomeVideos::default();
    resolve_folder(tree, tree.root(), None, &mut found);
    found
}

/// Adds `folder`'s videos and subfolders (with videos) to `found`;
/// whether it held any video, directly or below.
fn resolve_folder(
    tree: &FolderTree,
    folder: &Path,
    parent: Option<&Path>,
    found: &mut ResolvedHomeVideos,
) -> bool {
    let mut has_videos = false;
    let mut subfolders = Vec::new();
    for entry in tree.resolvable(folder) {
        let name = entry.name();
        if entry.is_directory {
            if extras::folder_extra_type(&name).is_none() {
                subfolders.push(entry);
            }
        } else if movie_resolver::is_movie_video(&name) {
            has_videos = true;
            found.videos.push(HomeVideo {
                path: entry.path.clone(),
                name: extensions::stem(&name).to_owned(),
                parent: parent.map(Path::to_path_buf),
                nfo: folder_files::existing_file(tree, folder, &entry.path.with_extension("nfo")),
            });
        }
    }
    for subfolder in subfolders {
        // The folder goes in first and is taken out again when nothing
        // below it is a video, so parents stay before children.
        let position = found.folders.len();
        found.folders.push(HomeVideoFolder {
            path: subfolder.path.clone(),
            name: subfolder.name(),
            parent: parent.map(Path::to_path_buf),
        });
        if resolve_folder(tree, &subfolder.path, Some(&subfolder.path), found) {
            has_videos = true;
        } else {
            found.folders.truncate(position);
        }
    }
    has_videos
}
