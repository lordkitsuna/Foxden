//! `playlist_files`: the playlist files (`.m3u`, `.m3u8`) of a music or
//! mixed library's media folder, as Jellyfin's `PlaylistResolver` takes
//! them there: each is an audio playlist named after its file, in a
//! mixed folder. Jellyfin also reads `.pls`, `.wpl` and `.zpl`; these
//! are not read here (P23.4f).

use std::path::Path;
use std::path::PathBuf;

use crate::walk::FolderTree;

/// The playlist files read, by extension (case ignored).
pub const PLAYLIST_EXTENSIONS: &[&str] = &["m3u", "m3u8"];

/// Whether `path` names a playlist file this server reads.
#[must_use]
pub fn is_playlist_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            PLAYLIST_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// The playlist files below the walked media folder, in walk order.
#[must_use]
pub fn playlist_files(tree: &FolderTree) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![tree.root().to_path_buf()];
    while let Some(folder) = folders.pop() {
        let mut subfolders = Vec::new();
        for entry in tree.resolvable(&folder) {
            if entry.is_directory {
                subfolders.push(entry.path.clone());
            } else if is_playlist_file(&entry.path) {
                found.push(entry.path.clone());
            }
        }
        // Popped in name order.
        folders.extend(subfolders.into_iter().rev());
    }
    found
}
