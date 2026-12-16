//! Trickplay sets and chapter pictures made from a video's file, dropped
//! when the file changes (Jellyfin's
//! `ExternalDataManager.DeleteExternalItemDataAsync`, run when a refresh
//! finds a new write time: both trickplay folders, the chapters folder and
//! their rows) or the item goes (`LibraryManager`'s internal metadata
//! paths: the data folder's trickplay folder; the rows go by cascade).

use std::io;
use std::path::Path;

use foxden_core::ItemId;
use foxden_core::ServerPaths;
use foxden_core::TrickplayLocation;
use foxden_db::Database;

use crate::LibraryError;
use crate::build::ScannedItem;

/// Drops the trickplay sets and chapter pictures of the videos in `items`
/// whose files changed; `data_dir` is the program data folder.
///
/// # Errors
/// The database fails.
pub async fn prune_changed(
    database: &Database,
    data_dir: &Path,
    items: &[ScannedItem],
) -> Result<(), LibraryError> {
    let data = ServerPaths::internal_data_dir_of(data_dir);
    let metadata = ServerPaths::metadata_dir_of(data_dir);
    for scanned in items {
        if !scanned.file_changed {
            continue;
        }
        let item = &scanned.item;
        let Some(path) = item.path.as_deref() else {
            continue;
        };
        tracing::info!(path, "File changed, pruning extracted data");
        for location in [TrickplayLocation::DataFolder, TrickplayLocation::WithMedia] {
            remove_folder(&foxden_core::trickplay_dir(
                &data,
                item.id,
                Path::new(path),
                location,
            ))
            .await;
        }
        remove_folder(&ServerPaths::chapter_images_dir(&metadata, item.id)).await;
        database.trickplay().delete_item(item.id).await?;
        database.items().clear_chapter_images(item.id).await?;
    }
    Ok(())
}

/// Removes the data folder's trickplay folders and the chapter pictures
/// of the items `gone`.
pub async fn remove_gone(data_dir: &Path, gone: &[ItemId]) {
    let data = ServerPaths::internal_data_dir_of(data_dir);
    let metadata = ServerPaths::metadata_dir_of(data_dir);
    for id in gone {
        remove_folder(&foxden_core::trickplay_data_dir(&data, *id)).await;
        remove_folder(&ServerPaths::chapter_images_dir(&metadata, *id)).await;
    }
}

/// Removes `folder` and what it holds, if it exists.
async fn remove_folder(folder: &Path) {
    match tokio::fs::remove_dir_all(folder).await {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(folder = %folder.display(), %error, "Unable to prune extracted data");
        }
    }
}
