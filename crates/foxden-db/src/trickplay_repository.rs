//! `TrickplayRepository`: the `trickplay_infos` table, one row per item
//! and thumbnail width (`TrickplayManager`'s `TrickplayInfos`).

use foxden_core::ItemId;
use foxden_core::TrickplayInfo;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A video the trickplay task looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrickplayVideo {
    pub id: ItemId,
    /// Its library (`top_parent_id`).
    pub library_id: Option<ItemId>,
    pub path: String,
    pub run_time_ticks: Option<i64>,
}

/// Reads and writes trickplay sets.
#[derive(Debug, Clone, Copy)]
pub struct TrickplayRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> TrickplayRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The sets of `items`, by item then width.
    ///
    /// # Errors
    /// The query fails.
    pub async fn of_items(&self, items: &[ItemId]) -> Result<Vec<TrickplayInfo>, Error> {
        let ids: Vec<Uuid> = items.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query!(
            "SELECT item_id, width, height, tile_width, tile_height, thumbnail_count,
                    interval, bandwidth
             FROM trickplay_infos WHERE item_id = ANY($1) ORDER BY item_id, width",
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        let mut infos = Vec::with_capacity(rows.len());
        for row in rows {
            infos.push(TrickplayInfo {
                item_id: ItemId::from_uuid(row.item_id),
                width: row.width,
                height: row.height,
                tile_width: row.tile_width,
                tile_height: row.tile_height,
                thumbnail_count: row.thumbnail_count,
                interval: row.interval,
                bandwidth: row.bandwidth,
            });
        }
        Ok(infos)
    }

    /// The set of `item` at `width`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, item: ItemId, width: i32) -> Result<Option<TrickplayInfo>, Error> {
        let row = sqlx::query!(
            "SELECT height, tile_width, tile_height, thumbnail_count, interval, bandwidth
             FROM trickplay_infos WHERE item_id = $1 AND width = $2",
            item.as_uuid(),
            width,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(|row| TrickplayInfo {
            item_id: item,
            width,
            height: row.height,
            tile_width: row.tile_width,
            tile_height: row.tile_height,
            thumbnail_count: row.thumbnail_count,
            interval: row.interval,
            bandwidth: row.bandwidth,
        }))
    }

    /// Stores `info`, replacing the item's set of that width.
    ///
    /// # Errors
    /// The query fails.
    pub async fn save(&self, info: &TrickplayInfo) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO trickplay_infos (item_id, width, height, tile_width, tile_height,
                 thumbnail_count, interval, bandwidth)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (item_id, width) DO UPDATE SET
                 height = EXCLUDED.height, tile_width = EXCLUDED.tile_width,
                 tile_height = EXCLUDED.tile_height,
                 thumbnail_count = EXCLUDED.thumbnail_count,
                 interval = EXCLUDED.interval, bandwidth = EXCLUDED.bandwidth",
            info.item_id.as_uuid(),
            info.width,
            info.height,
            info.tile_width,
            info.tile_height,
            info.thumbnail_count,
            info.interval,
            info.bandwidth,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Deletes every set of `item`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_item(&self, item: ItemId) -> Result<(), Error> {
        sqlx::query!(
            "DELETE FROM trickplay_infos WHERE item_id = $1",
            item.as_uuid()
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Deletes every set of `items` in one statement; the items that had
    /// one.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_items(&self, items: &[ItemId]) -> Result<Vec<ItemId>, Error> {
        let ids: Vec<Uuid> = items.iter().map(|id| id.as_uuid()).collect();
        let deleted = sqlx::query_scalar!(
            r#"WITH deleted AS (
                   DELETE FROM trickplay_infos WHERE item_id = ANY($1) RETURNING item_id
               )
               SELECT DISTINCT item_id AS "item_id!" FROM deleted"#,
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(deleted.into_iter().map(ItemId::from_uuid).collect())
    }

    /// Every video file in the libraries (the task's query: video media,
    /// not virtual, not a folder), extras included, by id. Owned
    /// libraries' videos (remote, no file) are left out.
    ///
    /// # Errors
    /// The query fails.
    pub async fn videos(&self) -> Result<Vec<TrickplayVideo>, Error> {
        let rows = sqlx::query!(
            r#"SELECT id, top_parent_id, path AS "path!", run_time_ticks
               FROM items
               WHERE media_type = 'Video' AND NOT is_virtual AND NOT is_folder
                 AND path IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM libraries owned
                                 WHERE owned.id = items.top_parent_id
                                   AND owned.owner_id IS NOT NULL)
               ORDER BY id"#,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| TrickplayVideo {
                id: ItemId::from_uuid(row.id),
                library_id: row.top_parent_id.map(ItemId::from_uuid),
                path: row.path,
                run_time_ticks: row.run_time_ticks,
            })
            .collect())
    }

    /// The videos at or below `root` (children by folder, extras by
    /// owner), as `videos` gives them.
    ///
    /// # Errors
    /// The query fails.
    pub async fn videos_under(&self, root: ItemId) -> Result<Vec<TrickplayVideo>, Error> {
        let rows = sqlx::query!(
            r#"WITH RECURSIVE tree (id) AS (
                   SELECT id FROM items WHERE id = $1
                   UNION
                   SELECT child.id FROM items child
                   JOIN tree ON child.parent_id = tree.id OR child.owner_id = tree.id
               )
               SELECT items.id, items.top_parent_id, items.path AS "path!",
                      items.run_time_ticks
               FROM items JOIN tree ON tree.id = items.id
               WHERE items.media_type = 'Video' AND NOT items.is_virtual
                 AND NOT items.is_folder AND items.path IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM libraries owned
                                 WHERE owned.id = items.top_parent_id
                                   AND owned.owner_id IS NOT NULL)
               ORDER BY items.id"#,
            root.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| TrickplayVideo {
                id: ItemId::from_uuid(row.id),
                library_id: row.top_parent_id.map(ItemId::from_uuid),
                path: row.path,
                run_time_ticks: row.run_time_ticks,
            })
            .collect())
    }
}
