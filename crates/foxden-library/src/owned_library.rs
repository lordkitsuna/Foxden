//! Libraries one user owns (P20.9: their rustpiped subscriptions): kept
//! as rows, never scanned, seen only by their owner.

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_db::Database;
use uuid::Uuid;

use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::build;
use crate::build::BuildContext;

/// The highest number a taken name gets before giving up.
const MAX_NUMBER: u32 = 100;

/// A new library named `name` (numbered while the owner has one of that
/// name), owned by `owner`, with its root and library folder items.
///
/// # Errors
/// The database fails, or the owner does not exist.
pub async fn create_owned_library(
    database: &Database,
    settings: &RowLibrarySettings<'_>,
    owner: Uuid,
    name: &str,
    library_type: LibraryType,
) -> Result<Library, LibraryError> {
    let base = foxden_core::valid_file_name(name.trim());
    let mut library = Library {
        id: owned_library_id(settings, owner, &base),
        name: base.clone(),
        library_type: Some(library_type),
        options: LibraryOptions {
            enable_realtime_monitor: false,
            ..LibraryOptions::default()
        },
    };
    let mut number = 1;
    while !database.libraries().insert_owned(&library, owner).await? {
        if number >= MAX_NUMBER {
            return Err(LibraryError::InvalidArgument(format!(
                "no free library name like {base}"
            )));
        }
        number += 1;
        library.name = format!("{base}{number}");
        library.id = owned_library_id(settings, owner, &library.name);
    }
    let context = BuildContext {
        data_dir: settings.data_dir,
        path_case: settings.path_case,
        sort: settings.sort,
        library: &library,
        now: settings.now,
        content_types: &[],
        // Only the root folders are built here.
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

/// Deletes the owned library and its items: the items first, as items
/// whose library row is gone would show to everyone.
///
/// # Errors
/// The database fails.
pub async fn delete_owned_library(database: &Database, id: ItemId) -> Result<(), LibraryError> {
    // The folder item; the items below it go by cascade.
    database.items().delete_many(&[id]).await?;
    database.libraries().delete(id).await?;
    Ok(())
}

/// An id no shared library and no other owner's library can have: the
/// key of a folder under `root/owned/<owner>`, where nothing is stored.
fn owned_library_id(settings: &RowLibrarySettings<'_>, owner: Uuid, name: &str) -> ItemId {
    let path = settings
        .data_dir
        .join("root")
        .join("owned")
        .join(owner.to_string())
        .join(name);
    ItemId::from_key(
        ItemKind::CollectionFolder,
        &path.to_string_lossy(),
        &settings.data_dir.to_string_lossy(),
        settings.path_case,
    )
    .expect("a collection folder has a .NET type and a path")
}
