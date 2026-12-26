//! `ItemDeletion`: deleting an item from the library (Jellyfin's
//! `LibraryManager.DeleteItem`).
//!
//! Unlike Jellyfin, the server never deletes media (ADR 0070): the media
//! belong to the *arr manager, and this holds whether or not the process
//! lock is in force. `CanDelete` allows only collections and playlists
//! (`item_access::can_delete`), and from disk only their own file or
//! folder goes ([`own_path`]): one strictly inside the server's internal
//! data folder, where they are kept, compared as given and with links and
//! `..` resolved, and apart from every library folder. Anything else is
//! only forgotten by the library. The items' metadata folders (the
//! server's) go too.

use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ServerPaths;
use foxden_library::folder_overlap;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;

use crate::ApiError;
use crate::AppState;
use crate::events::server_events;
use crate::library::media_folders;

/// Deletes `item` and everything under it from the library, with the
/// collection's or playlist's own file or folder ([`own_path`]), and
/// announces the removal. Media files stay where they are.
///
/// # Errors
/// The database fails. Disk errors are logged, as in Jellyfin.
pub async fn delete_item(state: &AppState, item: &Item) -> Result<(), ApiError> {
    let items = state.database.items();
    let below = items.descendants(item.id).await?;
    let mut removed = vec![item.clone()];
    removed.extend(items.get_many(&below).await?);
    let data_root = state.environment.paths.internal_data_dir();
    // The media libraries' folders: the Collections library's own folder
    // is in the data folder, where collections are kept.
    let mut locations = media_folders::locations(state).await?;
    locations.retain(|location| !folder_overlap::is_within(Path::new(location), &data_root));
    let own = own_path(item, &data_root, &locations);
    tracing::info!(
        kind = item.kind.as_str(),
        name = %item.names.name,
        own = ?own,
        "deleting an item"
    );
    if let Some(own) = own {
        remove_own(&own).await;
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

/// The file or folder deleting `item` removes from disk: a collection's
/// or playlist's path, when it lies strictly inside `data_root` (the
/// server's internal data folder) both as given and with links and `..`
/// resolved, and overlaps no library folder in `locations`. `None` for
/// every other item and path: the library only forgets it.
#[must_use]
pub fn own_path(item: &Item, data_root: &Path, locations: &[String]) -> Option<PathBuf> {
    if !matches!(item.kind, ItemKind::BoxSet | ItemKind::Playlist) {
        return None;
    }
    let path = Path::new(item.path.as_deref().filter(|path| !path.is_empty())?);
    let plain = path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir));
    let strictly_inside = |path: &Path, root: &Path| path != root && path.starts_with(root);
    let inside = plain
        && strictly_inside(path, data_root)
        && strictly_inside(
            &folder_overlap::resolved(path),
            &folder_overlap::resolved(data_root),
        );
    let apart = media_folders::overlapping(path, locations).is_none();
    (inside && apart).then(|| path.to_path_buf())
}

/// Removes `own` (a folder with everything in it, or a file; a link
/// itself, never what it leads to); failures are logged (a missing path
/// is no error).
async fn remove_own(own: &Path) {
    let result = match tokio::fs::symlink_metadata(own).await {
        Ok(found) if found.is_dir() => tokio::fs::remove_dir_all(own).await,
        // A playlist kept in a file, or a link.
        Ok(_) => tokio::fs::remove_file(own).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(?own, "not on disk, only removed from the library");
        }
        Err(error) => tracing::error!(?own, %error, "deleting from disk failed"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::path::PathBuf;

    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;

    use super::own_path;

    fn item(kind: ItemKind, path: &Path) -> Item {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::new_v4()), kind, "x");
        item.path = Some(path.to_string_lossy().into_owned());
        item
    }

    fn locations() -> Vec<String> {
        vec!["/media/movies".to_owned()]
    }

    #[test]
    fn collections_and_playlists_go_from_the_data_folder() {
        let data = Path::new("/var/lib/foxden/data");
        let crime = data.join("collections").join("Crime [boxset]");
        assert_eq!(
            own_path(&item(ItemKind::BoxSet, &crime), data, &locations()),
            Some(crime.clone())
        );
        let mix = data.join("playlists").join("Mix");
        assert_eq!(
            own_path(&item(ItemKind::Playlist, &mix), data, &locations()),
            Some(mix)
        );
        assert_eq!(
            own_path(&item(ItemKind::BoxSet, data), data, &locations()),
            None,
            "never the data folder itself"
        );
        assert_eq!(
            own_path(
                &item(ItemKind::Playlist, &data.join("playlists").join("..")),
                data,
                &locations()
            ),
            None,
            "no climbing out"
        );
    }

    #[test]
    fn media_never_go_from_disk() {
        let data = Path::new("/var/lib/foxden/data");
        let heat = PathBuf::from("/media/movies/Heat (1995)/Heat.mkv");
        for kind in [
            ItemKind::Movie,
            ItemKind::Video,
            ItemKind::Episode,
            ItemKind::Series,
            ItemKind::Audio,
        ] {
            assert_eq!(own_path(&item(kind, &heat), data, &locations()), None);
            assert_eq!(
                own_path(&item(kind, &data.join("x")), data, &locations()),
                None,
                "{kind:?} even in the data folder"
            );
        }
        assert_eq!(
            own_path(
                &item(ItemKind::BoxSet, Path::new("/media/movies/Crime")),
                data,
                &locations()
            ),
            None,
            "a collection folder in a library"
        );
        let over_media = ["/var/lib/foxden/data/collections".to_owned()];
        assert_eq!(
            own_path(
                &item(ItemKind::BoxSet, &data.join("collections").join("Crime")),
                data,
                &over_media
            ),
            None,
            "a library over the data folder"
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_data_folder_are_not_followed() {
        let root = tempfile::tempdir().expect("temp dir");
        let media = root.path().join("media");
        std::fs::create_dir_all(media.join("Crime")).expect("folders");
        let data = root.path().join("data");
        let collections = data.join("collections");
        std::fs::create_dir_all(&collections).expect("folders");
        std::os::unix::fs::symlink(&media, collections.join("link")).expect("a link");
        let crime = collections.join("link").join("Crime");
        let locations = vec![media.to_string_lossy().into_owned()];
        assert_eq!(
            own_path(&item(ItemKind::BoxSet, &crime), &data, &locations),
            None,
            "a link into a library"
        );
        assert_eq!(
            own_path(&item(ItemKind::BoxSet, &crime), &data, &[]),
            None,
            "a link out of the data folder, library or not"
        );
    }
}
