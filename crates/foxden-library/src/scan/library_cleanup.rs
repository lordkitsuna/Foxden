//! `remove_deleted_libraries`: items of libraries that no longer exist.

use std::collections::HashSet;

use foxden_core::ItemId;
use foxden_db::Database;

use crate::LibraryError;

/// Deletes the collection folders (and, by cascade, every item below
/// them) of libraries that were removed. Returns how many folders went.
///
/// # Errors
/// The database fails.
pub async fn remove_deleted_libraries(database: &Database) -> Result<u64, LibraryError> {
    let libraries: HashSet<ItemId> = database
        .libraries()
        .all()
        .await?
        .into_iter()
        .map(|library| library.id)
        .collect();
    let gone: Vec<ItemId> = database
        .items()
        .collection_folder_ids()
        .await?
        .into_iter()
        .filter(|id| !libraries.contains(id))
        .collect();
    Ok(database.items().delete_many(&gone).await?)
}
