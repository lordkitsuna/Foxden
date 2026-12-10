//! The Collections library: Jellyfin's `CollectionManager` makes a
//! boxsets library at `DataPath/collections` for the first collection.
//! Here it is a row and its folder items only (ADR 0016).

use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::Utc;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaPathInfo;
use jf_core::PathCase;
use jf_db::Database;

use crate::LibraryError;
use crate::VirtualFolders;
use crate::build;
use crate::build::BuildContext;
use crate::build::SortSettings;

/// What making the library's items needs.
#[derive(Debug, Clone, Copy)]
pub struct CollectionsSettings<'a> {
    /// The program data path.
    pub data_dir: &'a Path,
    pub path_case: PathCase,
    pub sort: &'a SortSettings,
    pub now: DateTime<Utc>,
}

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
    settings: &CollectionsSettings<'_>,
) -> Result<Library, LibraryError> {
    let path = collections_path(settings.data_dir)
        .to_string_lossy()
        .into_owned();
    let libraries = database.libraries().all().await?;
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
