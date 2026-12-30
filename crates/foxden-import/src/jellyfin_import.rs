//! `JellyfinImport`: everything taken from a Jellyfin installation's
//! database and folders, written into this server's empty database in
//! one transaction (ADR 0059).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ServerPaths;
use foxden_db::BulkInsert;
use foxden_db::CopyRows;
use foxden_db::Database;
use foxden_db::ItemAncestors;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;

use crate::activity_rows;
use crate::device_rows::DeviceRows;
use crate::display_preference_rows;
use crate::file_copy::FileCopy;
use crate::image_rows::ImageRows;
use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::item_rows::ItemRows;
use crate::jellyfin_libraries::JellyfinLibraries;
use crate::jellyfin_source::JellyfinSource;
use crate::list_rows::ListRows;
use crate::media_rows::MediaRows;
use crate::trickplay_files::TrickplayFiles;
use crate::user_data_rows::UserDataRows;
use crate::user_rows::UserRows;

/// Items saved per statement.
const ITEM_BATCH: usize = 2000;

/// This server's folders, where imported files go.
#[derive(Debug, Clone, Copy)]
pub struct ImportTarget<'a> {
    /// The program data folder.
    pub data_dir: &'a Path,
    /// The configuration folder.
    pub config_dir: &'a Path,
    /// The trickplay folder (`TrickplayStore::root`, ADR 0071).
    pub trickplay_dir: &'a Path,
}

/// How many rows went into one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedRows {
    /// The table.
    pub table: &'static str,
    /// How many rows were copied into it.
    pub rows: u64,
}

/// What an import will write.
#[derive(Debug, Clone, PartialEq)]
pub struct JellyfinImport {
    /// Rows per table, each after the tables it references.
    tables: Vec<CopyRows>,
    /// Items, each after the items it links to.
    items: Vec<Item>,
    ancestors: Vec<ItemAncestors>,
    /// Jellyfin's item ids with ours.
    ids: ItemIds,
    media: MediaRows,
    /// Rows that refer to items, written after them.
    item_tables: Vec<CopyRows>,
    files: Vec<FileCopy>,
    notes: Vec<String>,
}

impl JellyfinImport {
    /// Reads what `source` holds, mapped to `target`.
    ///
    /// # Errors
    /// The source cannot be read or holds values Jellyfin does not write.
    pub fn read(source: &JellyfinSource, target: &ImportTarget<'_>) -> Result<Self, ImportError> {
        let libraries = JellyfinLibraries::read(source, target.data_dir)?;
        let users = UserRows::read(source, target.config_dir)?;
        let devices = DeviceRows::read(source)?;
        let mut items = ItemRows::read(source, target.data_dir)?;
        let paths = source.target_paths(target.data_dir);
        let metadata = ServerPaths::metadata_dir_of(target.data_dir);
        let modified: HashMap<ItemId, DateTime<Utc>> = items
            .items
            .iter()
            .map(|item| (item.id, item.dates.date_modified))
            .collect();
        let mut media = MediaRows::read(source, &paths, &metadata, &items.ids, &modified)?;
        let mut images = ImageRows::read(source, &paths, &items.ids)?;
        for item in &mut items.items {
            item.images = images.images.remove(&item.id).unwrap_or_default();
        }
        // Folders without a primary show a child's, as a first scan does.
        foxden_library::build::primary_from_children_of(&mut items.items, &items.ancestors);
        let mut user_data = UserDataRows::read(source, &items.items, &items.ids)?;
        let mut lists = ListRows::read(source, &paths, &items.items, &items.ids)?;
        let media_paths: HashMap<ItemId, &str> = items
            .items
            .iter()
            .filter_map(|item| item.path.as_deref().map(|path| (item.id, path)))
            .collect();
        let mut trickplay =
            TrickplayFiles::read(source, target.trickplay_dir, &items.ids, &media_paths)?;
        let mut notes = users.notes;
        notes.append(&mut items.notes);
        notes.append(&mut images.notes);
        notes.append(&mut user_data.notes);
        notes.append(&mut lists.notes);
        notes.append(&mut trickplay.notes);
        notes.append(&mut media.notes);
        let mut files = users.files;
        files.append(&mut images.files);
        files.append(&mut trickplay.files);
        files.append(&mut media.files);
        // The server id (Jellyfin's `DeviceId`): clients know the server by
        // it, and their saved sign-ins with it.
        let internal_data = ServerPaths::internal_data_dir_of(target.data_dir);
        let server_id = source.folders().data.join("device.txt");
        if server_id.is_file() {
            files.push(FileCopy {
                from: server_id,
                to: internal_data.join("device.txt"),
            });
        }
        let tables = vec![
            libraries.rows(),
            users.users,
            users.preferences,
            users.access_schedules,
            devices.api_keys,
            devices.devices,
            devices.device_options,
            display_preference_rows::read(source, &items.ids)?,
            activity_rows::read(source, &items.ids)?,
        ];
        Ok(Self {
            tables,
            items: items.items,
            ancestors: items.ancestors,
            ids: items.ids,
            media,
            item_tables: vec![
                user_data.rows,
                lists.linked_children,
                lists.playlist_access,
                lists.playlist_shares,
            ],
            files,
            notes,
        })
    }

    /// What was left out while reading, one line each.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The id here of the item Jellyfin calls `jellyfin_id`, if it is
    /// imported: Jellyfin's own unless its media folder moved.
    #[must_use]
    pub fn item_id(&self, jellyfin_id: ItemId) -> Option<ItemId> {
        self.ids.get(jellyfin_id)
    }

    /// The items whose id changed because their media folder moved:
    /// Jellyfin's id with ours, in Jellyfin's id order.
    #[must_use]
    pub fn moved_ids(&self) -> BTreeMap<ItemId, ItemId> {
        self.ids.moved().collect()
    }

    /// The items to store, each after the items it links to.
    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The files to copy.
    #[must_use]
    pub fn files(&self) -> &[FileCopy] {
        &self.files
    }

    /// Copies the files, then writes the rows into `database`, which must
    /// hold no users, libraries or items; no row is stored when any step
    /// fails. The files are copied before the rows' transaction opens (it
    /// would otherwise sit idle through gigabytes of copying, and could
    /// pass `idle_in_transaction_session_timeout`); after a failure they
    /// stay, and the next import replaces them.
    ///
    /// # Errors
    /// The database is not empty, a row does not fit, or a file cannot be
    /// copied.
    pub async fn write(&self, database: &Database) -> Result<Vec<ImportedRows>, ImportError> {
        // Refused before anything is copied, and again in the transaction.
        Self::require_empty(
            &mut BulkInsert::begin(database.pool())
                .await
                .map_err(ImportError::target)?,
        )
        .await?;
        let files = self.files.clone();
        tokio::task::spawn_blocking(move || {
            for file in &files {
                file.run()?;
            }
            Ok::<(), ImportError>(())
        })
        .await
        .map_err(|error| {
            ImportError::Unsupported(format!("copying the files stopped: {error}"))
        })??;
        let mut insert = BulkInsert::begin(database.pool())
            .await
            .map_err(ImportError::target)?;
        Self::require_empty(&mut insert).await?;
        let mut imported = Vec::new();
        for rows in &self.tables {
            let count = insert.copy(rows).await.map_err(ImportError::target)?;
            imported.push(ImportedRows {
                table: rows.table(),
                rows: count,
            });
        }
        self.write_items(&mut insert, &mut imported).await?;
        self.write_media(&mut insert, &mut imported).await?;
        insert.commit().await.map_err(ImportError::target)?;
        Ok(imported)
    }

    /// Fails unless the target holds no users, libraries or items.
    async fn require_empty(insert: &mut BulkInsert) -> Result<(), ImportError> {
        if insert
            .target_is_empty()
            .await
            .map_err(ImportError::target)?
        {
            return Ok(());
        }
        Err(ImportError::Unsupported(
            "this server has users, libraries or items already; import into a new database"
                .to_owned(),
        ))
    }

    /// Saves the items and their ancestors, in link order.
    async fn write_items(
        &self,
        insert: &mut BulkInsert,
        imported: &mut Vec<ImportedRows>,
    ) -> Result<(), ImportError> {
        let mut items = 0;
        for batch in self.items.chunks(ITEM_BATCH) {
            insert
                .save_items(batch)
                .await
                .map_err(ImportError::target)?;
            items += batch.len();
        }
        for batch in self.ancestors.chunks(ITEM_BATCH) {
            insert
                .save_ancestors(batch)
                .await
                .map_err(ImportError::target)?;
        }
        for batch in self.items.chunks(ITEM_BATCH) {
            insert
                .save_loudness(batch)
                .await
                .map_err(ImportError::target)?;
        }
        imported.push(ImportedRows {
            table: "items",
            rows: u64::try_from(items).unwrap_or(u64::MAX),
        });
        Ok(())
    }

    /// Saves the items' media rows.
    async fn write_media(
        &self,
        insert: &mut BulkInsert,
        imported: &mut Vec<ImportedRows>,
    ) -> Result<(), ImportError> {
        let media: Vec<&ItemMedia> = self.media.media.iter().collect();
        for batch in media.chunks(ITEM_BATCH) {
            insert
                .save_media(batch)
                .await
                .map_err(ImportError::target)?;
        }
        let keyframes: Vec<&ItemKeyframes> = self.media.keyframes.iter().collect();
        for batch in keyframes.chunks(ITEM_BATCH) {
            insert
                .save_keyframes(batch)
                .await
                .map_err(ImportError::target)?;
        }
        let after_items = [&self.media.segments, &self.media.trickplay]
            .into_iter()
            .chain(&self.item_tables);
        for rows in after_items {
            let count = insert.copy(rows).await.map_err(ImportError::target)?;
            imported.push(ImportedRows {
                table: rows.table(),
                rows: count,
            });
        }
        Ok(())
    }
}
