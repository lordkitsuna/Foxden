//! `ItemDeletion`: deleting an item from the library and from disk
//! (Jellyfin's `LibraryManager.DeleteItem` with `DeleteFileLocation`).
//!
//! What goes from disk (`GetDeletePaths`):
//! - a folder item (series, season, collection, playlist, a disc
//!   folder): its folder;
//! - a movie, music video or video alone in its folder: that folder
//!   (Jellyfin's `IsInMixedFolder` is false). "Alone" is read from the
//!   library here: no other item has its path in the folder, the item's
//!   own extras aside;
//! - anything else (episodes, tracks, files sharing a folder): the file
//!   and the files beside it whose names start with its name and whose
//!   extensions are pictures, NFOs or subtitles.
//!
//! Safer than Jellyfin: nothing is deleted from disk unless it lies
//! strictly inside one of the item's library folders, or inside the
//! server's data folder (collections and playlists). Otherwise only the
//! library forgets the item. The items' metadata folders go too.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ServerPaths;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;

use crate::ApiError;
use crate::AppState;
use crate::events::server_events;

/// Jellyfin's `_supportedExtensions`: the pictures, NFOs and subtitles
/// deleted with a file.
const SIDECAR_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "tbn", "gif", "svg", "nfo", "xml", "srt", "vtt", "sub", "sup",
    "idx", "txt", "edl", "bif", "smi", "ttml", "lrc", "elrc",
];

/// What deleting an item removes from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskTarget {
    /// A folder, with everything in it.
    Folder(PathBuf),
    /// A file and its sidecar files.
    File(PathBuf),
    /// Nothing: the path is outside every allowed folder.
    Nothing,
}

/// The disk target for `item` at `path`. `alone_in_folder` says whether
/// no other item lies in the file's folder; `allowed` are the folders
/// deletion may happen strictly inside.
#[must_use]
pub fn disk_target(
    item: &Item,
    path: &Path,
    alone_in_folder: bool,
    allowed: &[PathBuf],
) -> DiskTarget {
    // Strictly inside an allowed folder, and holding none. `..` could
    // climb out while still starting with the folder's components.
    let deletable = |target: &Path| {
        let climbs = target
            .components()
            .any(|component| component == std::path::Component::ParentDir);
        let inside = !climbs
            && allowed
                .iter()
                .any(|root| target != root.as_path() && target.starts_with(root));
        inside && !allowed.iter().any(|root| root.starts_with(target))
    };
    if item.is_folder {
        return if deletable(path) {
            DiskTarget::Folder(path.to_path_buf())
        } else {
            DiskTarget::Nothing
        };
    }
    if alone_in_folder && owns_its_folder(item.kind) {
        // A folder of its own, unless that is a library folder.
        if let Some(folder) = path.parent().filter(|folder| deletable(folder)) {
            return DiskTarget::Folder(folder.to_path_buf());
        }
    }
    if deletable(path) {
        DiskTarget::File(path.to_path_buf())
    } else {
        DiskTarget::Nothing
    }
}

/// Kinds Jellyfin gives a folder of their own when alone in it (`Video`
/// and its subclasses but episodes, whose folder is the season's).
fn owns_its_folder(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Movie | ItemKind::MusicVideo | ItemKind::Video
    )
}

/// Deletes `item` and everything under it, from disk (as `disk_target`
/// says) and from the library, and announces the removal.
///
/// # Errors
/// The database fails. Disk errors are logged, as in Jellyfin.
pub async fn delete_item(state: &AppState, item: &Item) -> Result<(), ApiError> {
    let items = state.database.items();
    let below = items.descendants(item.id).await?;
    let mut removed = vec![item.clone()];
    removed.extend(items.get_many(&below).await?);
    if let Some(path) = item.path.as_deref().filter(|path| !path.is_empty()) {
        let target = target_of(state, item, Path::new(path), &below).await?;
        tracing::info!(
            kind = item.kind.as_str(),
            name = %item.names.name,
            ?target,
            "deleting an item"
        );
        remove_from_disk(&target).await;
        // Its other versions' files sit beside its own (ADR 0080); a
        // folder taken whole took them too.
        if matches!(target, DiskTarget::File(_)) {
            for version in removed.iter().skip(1).filter(|below| below.is_version()) {
                if let Some(path) = version.path.as_deref().filter(|path| !path.is_empty()) {
                    remove_from_disk(&DiskTarget::File(PathBuf::from(path))).await;
                }
            }
        }
    }
    let ids: Vec<ItemId> = removed.iter().map(|removed| removed.id).collect();
    items.delete_many(&ids).await?;
    let metadata_dir = state.environment.paths.metadata_dir();
    for id in &ids {
        let folder = ServerPaths::item_metadata_dir(&metadata_dir, *id);
        match tokio::fs::remove_dir_all(&folder).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(?folder, %error, "a metadata folder cannot be deleted"),
        }
    }
    let changes = LibraryChanges {
        removed: removed.iter().map(ChangedItem::from_item).collect(),
        ..LibraryChanges::default()
    };
    state.feeds.library_changes.record(&state.config, &changes);
    server_events::library_changed(&state.events, &changes);
    Ok(())
}

/// The disk target of `item`, whose descendants and extras are `below`.
async fn target_of(
    state: &AppState,
    item: &Item,
    path: &Path,
    below: &[ItemId],
) -> Result<DiskTarget, ApiError> {
    let mut allowed = vec![state.environment.paths.data_dir.clone()];
    if let Some(library) = item.links.top_parent_id
        && let Some(library) = state.database.libraries().get(library).await?
    {
        for info in library.options.path_infos {
            allowed.push(PathBuf::from(info.path));
        }
    }
    let mut alone_in_folder = false;
    if !item.is_folder
        && owns_its_folder(item.kind)
        && let Some(folder) = path.parent()
    {
        let in_folder = state
            .database
            .items()
            .ids_under_path(&folder.to_string_lossy())
            .await?;
        alone_in_folder = in_folder
            .iter()
            .all(|id| *id == item.id || below.contains(id));
    }
    Ok(disk_target(item, path, alone_in_folder, &allowed))
}

/// Removes `target`; failures are logged (a missing path is no error).
async fn remove_from_disk(target: &DiskTarget) {
    let result = match target {
        DiskTarget::Nothing => return,
        DiskTarget::Folder(folder) => match tokio::fs::metadata(folder).await {
            Ok(found) if found.is_dir() => tokio::fs::remove_dir_all(folder).await,
            // A folder item stored in a file (a playlist file).
            Ok(_) => tokio::fs::remove_file(folder).await,
            Err(error) => Err(error),
        },
        DiskTarget::File(file) => remove_with_sidecars(file).await,
    };
    match result {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(?target, "not on disk, only removed from the library");
        }
        Err(error) => tracing::error!(?target, %error, "deleting from disk failed"),
    }
}

/// Removes `file` and the sidecar files beside it.
async fn remove_with_sidecars(file: &Path) -> std::io::Result<()> {
    tokio::fs::remove_file(file).await?;
    let (Some(folder), Some(stem)) = (file.parent(), file.file_stem()) else {
        return Ok(());
    };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut entries = tokio::fs::read_dir(folder).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if is_sidecar(&path, &stem)
            && entry.file_type().await?.is_file()
            && let Err(error) = tokio::fs::remove_file(&path).await
        {
            tracing::warn!(?path, %error, "a sidecar file cannot be deleted");
        }
    }
    Ok(())
}

/// Whether `path` is a sidecar of a file named `stem` (lower case).
fn is_sidecar(path: &Path, stem: &str) -> bool {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    let name = path
        .file_stem()
        .map(|name| name.to_string_lossy().to_lowercase());
    match (extension, name) {
        (Some(extension), Some(name)) => {
            SIDECAR_EXTENSIONS.contains(&extension.as_str()) && name.starts_with(stem)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::path::PathBuf;

    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;

    use super::DiskTarget;
    use super::disk_target;
    use super::is_sidecar;

    fn item(kind: ItemKind, is_folder: bool) -> Item {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::new_v4()), kind, "x");
        item.is_folder = is_folder;
        item
    }

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/media/movies"), PathBuf::from("/data")]
    }

    #[test]
    fn a_movie_alone_takes_its_folder() {
        let movie = item(ItemKind::Movie, false);
        let path = Path::new("/media/movies/Heat (1995)/Heat.mkv");
        assert_eq!(
            disk_target(&movie, path, true, &roots()),
            DiskTarget::Folder(PathBuf::from("/media/movies/Heat (1995)"))
        );
        assert_eq!(
            disk_target(&movie, path, false, &roots()),
            DiskTarget::File(path.to_path_buf()),
            "sharing its folder"
        );
    }

    #[test]
    fn library_folders_are_never_deleted() {
        let movie = item(ItemKind::Movie, false);
        let in_root = Path::new("/media/movies/Heat.mkv");
        assert_eq!(
            disk_target(&movie, in_root, true, &roots()),
            DiskTarget::File(in_root.to_path_buf()),
            "its folder is the library's"
        );
        let outside = Path::new("/elsewhere/Heat.mkv");
        assert_eq!(
            disk_target(&movie, outside, false, &roots()),
            DiskTarget::Nothing
        );
        let series = item(ItemKind::Series, true);
        assert_eq!(
            disk_target(&series, Path::new("/media/movies"), false, &roots()),
            DiskTarget::Nothing,
            "a folder item at a library folder"
        );
        assert_eq!(
            disk_target(&series, Path::new("/media"), false, &roots()),
            DiskTarget::Nothing,
            "above one"
        );
    }

    #[test]
    fn no_climbing_out() {
        let playlist = item(ItemKind::Playlist, true);
        assert_eq!(
            disk_target(&playlist, Path::new("/data/playlists/.."), false, &roots()),
            DiskTarget::Nothing,
            "a playlist named .."
        );
    }

    #[test]
    fn episodes_keep_the_season_folder() {
        let episode = item(ItemKind::Episode, false);
        let path = Path::new("/media/movies/Show/Season 1/S01E01.mkv");
        assert_eq!(
            disk_target(&episode, path, true, &roots()),
            DiskTarget::File(path.to_path_buf())
        );
    }

    #[test]
    fn sidecars_share_the_name() {
        assert!(is_sidecar(Path::new("/f/Heat.en.srt"), "heat"));
        assert!(is_sidecar(Path::new("/f/Heat-poster.JPG"), "heat"));
        assert!(!is_sidecar(Path::new("/f/Heat 2.mkv"), "heat"), "media");
        assert!(
            !is_sidecar(Path::new("/f/Alien.srt"), "heat"),
            "another name"
        );
    }
}
