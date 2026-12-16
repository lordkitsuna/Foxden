//! `link_playlist_files`: after scans, each playlist made from a
//! playlist file (`resolve::playlist_files`) gets the file's entries as
//! its children, as Jellyfin's `PlaylistItemsProvider` reads them: lines
//! that are not empty and not `#` tags, relative ones taken from the
//! file's folder, kept when the file exists inside a library of a known
//! type (not collections; Jellyfin leaves out untyped libraries too) and
//! is one of its items. The playlist is open to every user, owned by no
//! one; edits through the API last until the next scan reads the file
//! again (the file is not written).

use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::PlaylistAccess;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use uuid::Uuid;

use crate::LibraryError;
use crate::resolve;

/// Links the entries of every playlist file; how many playlists changed.
///
/// # Errors
/// The database fails.
pub async fn link_playlist_files(database: &Database) -> Result<usize, LibraryError> {
    let query = ItemQuery {
        include_kinds: vec![ItemKind::Playlist],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let mut playlists = database.items().query(&query).await?.items;
    playlists.retain(|item| {
        item.path
            .as_deref()
            .is_some_and(|path| resolve::is_playlist_file(Path::new(path)))
    });
    if playlists.is_empty() {
        return Ok(0);
    }
    let roots = library_roots(database).await?;
    let mut changed = 0;
    for playlist in playlists {
        let id = playlist.id;
        let path = PathBuf::from(playlist.path.unwrap_or_default());
        let entries = match tokio::fs::read(&path).await {
            Ok(bytes) => entry_paths(&path, &String::from_utf8_lossy(&bytes)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot read a playlist file");
                continue;
            }
        };
        let mut kept = Vec::new();
        for entry in entries {
            let inside = roots.iter().any(|root| entry.starts_with(root));
            if inside
                && tokio::fs::metadata(&entry)
                    .await
                    .is_ok_and(|meta| meta.is_file())
            {
                kept.push(entry.to_string_lossy().into_owned());
            }
        }
        let found = database.items().media_ids_at_paths(&kept).await?;
        let children: Vec<ItemId> = kept
            .iter()
            .filter_map(|path| found.get(path).copied())
            .collect();
        let links = database.linked_children();
        if links.children(id).await? != children {
            links.set_children(id, &children).await?;
            changed += 1;
        }
        let access = database.playlist_access();
        if access.get(id).await?.is_none() {
            let open = PlaylistAccess {
                open_access: true,
                ..PlaylistAccess::new(Uuid::nil())
            };
            access.save(id, &open).await?;
        }
    }
    Ok(changed)
}

/// The media folders of the libraries whose items playlists may list.
async fn library_roots(database: &Database) -> Result<Vec<PathBuf>, LibraryError> {
    let mut roots = Vec::new();
    for library in database.libraries().shared().await? {
        let listed = library
            .library_type
            .is_some_and(|kind| !matches!(kind, LibraryType::BoxSets | LibraryType::Mixed));
        if listed {
            roots.extend(library.locations().into_iter().map(PathBuf::from));
        }
    }
    Ok(roots)
}

/// The entries of a playlist file at `playlist` with `text`, as
/// absolute paths (`MakeAbsolutePath`: `.` and `..` resolved).
fn entry_paths(playlist: &Path, text: &str) -> Vec<PathBuf> {
    let folder = playlist.parent().unwrap_or_else(|| Path::new("/"));
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        paths.push(normalized(&folder.join(line)));
    }
    paths
}

/// `path` with `.` and `..` resolved without reading the disk.
fn normalized(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_skip_tags_and_resolve_relative_paths() {
        let text = "\u{feff}#EXTM3U\n#EXTINF:123,Artist - Song\n../Album/01 Song.flac\n\n/music/Other/02.mp3\r\n./03.ogg\n";
        let paths = entry_paths(Path::new("/music/Lists/mix.m3u"), text);
        assert_eq!(
            paths,
            [
                PathBuf::from("/music/Album/01 Song.flac"),
                PathBuf::from("/music/Other/02.mp3"),
                PathBuf::from("/music/Lists/03.ogg"),
            ]
        );
    }
}
