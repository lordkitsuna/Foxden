//! The Collections library: Jellyfin's `CollectionManager` makes a
//! boxsets library at `DataPath/collections` for the first collection.
//! Here it is a row and its folder items only (ADR 0016).

use std::path::Path;
use std::path::PathBuf;

use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_db::Database;

use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::VirtualFolders;
use crate::build;
use crate::build::BuildContext;

/// `<program data>/data/collections`, the folder collections are under.
#[must_use]
pub fn collections_path(data_dir: &Path) -> PathBuf {
    data_dir.join("data").join("collections")
}

/// The library holding `collections_path`, made (named "Collections",
/// numbered if taken, with its root and library folder items) when there
/// is none (`EnsureLibraryFolder`).
///
/// # Errors
/// The database fails.
pub async fn collections_library(
    database: &Database,
    settings: &RowLibrarySettings<'_>,
) -> Result<Library, LibraryError> {
    let path = collections_path(settings.data_dir)
        .to_string_lossy()
        .into_owned();
    let libraries = database.libraries().shared().await?;
    let existing = libraries.into_iter().find(|library| {
        library
            .options
            .path_infos
            .iter()
            .any(|info| info.path == path)
    });
    if let Some(library) = existing {
        return Ok(library);
    }
    let options = LibraryOptions {
        path_infos: vec![MediaPathInfo { path }],
        enable_realtime_monitor: false,
        save_local_metadata: true,
        ..LibraryOptions::default()
    };
    let folders = VirtualFolders::new(database, settings.data_dir, settings.path_case);
    let library = folders
        .insert("Collections", Some(LibraryType::BoxSets), options)
        .await?;
    let context = BuildContext {
        data_dir: settings.data_dir,
        path_case: settings.path_case,
        sort: settings.sort,
        library: &library,
        now: settings.now,
        content_types: &[],
        // Only the root folder is built here.
        metadata_language: "",
    };
    let items = database.items();
    for scanned in build::library_items(&context, &[]) {
        items.save(&scanned.item).await?;
        items
            .set_ancestors(scanned.item.id, &scanned.ancestors)
            .await?;
    }
    Ok(library)
}
