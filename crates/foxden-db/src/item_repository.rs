//! `ItemRepository`: load, save and delete items with their side-table data
//! and ancestor rows.

use std::collections::HashMap;
use std::collections::HashSet;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::KeyframeData;
use foxden_core::ProviderIds;
use sqlx::PgConnection;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::ItemLists;
use crate::ItemPage;
use crate::ItemQuery;
use crate::TotalCount;
use crate::item_ancestors;
use crate::item_ancestors::ItemAncestors;
use crate::item_columns;
use crate::item_images;
use crate::item_keyframes;
use crate::item_keyframes::ItemKeyframes;
use crate::item_lists;
use crate::item_media;
use crate::item_media::ItemMedia;
use crate::item_row::ItemRow;
use crate::item_side_rows;
use crate::known_libraries;

/// Item storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct ItemRepository<'pool> {
    pub(crate) pool: &'pool PgPool,
}

impl<'pool> ItemRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The item with `id`, with its side-table data, or `None`.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn get(&self, id: ItemId) -> Result<Option<Item>, Error> {
        Ok(self.get_many(&[id]).await?.pop())
    }

    /// The items with these ids, in the order given; missing ids are
    /// skipped. One query regardless of how many ids.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn get_many(&self, ids: &[ItemId]) -> Result<Vec<Item>, Error> {
        self.get_many_with(ids, ItemLists::ALL).await
    }

    /// [`Self::get_many`] with only the lists `lists` asks for: for
    /// items that are shown, never for items to be saved.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn get_many_with(
        &self,
        ids: &[ItemId],
        lists: ItemLists,
    ) -> Result<Vec<Item>, Error> {
        let mut connection = self.pool.acquire().await?;
        fetch_items(&mut connection, ids, lists).await
    }

    /// One page of items matching `query` (with the lists
    /// `query.lists` asks for), with the total when asked for.
    /// Two queries regardless of page size (ids, then the items), plus a
    /// count only for a page past the end, all in one read-only snapshot so
    /// a concurrent scan cannot make the page and the total disagree.
    ///
    /// # Errors
    /// A query fails or a stored value is not valid.
    pub async fn query(&self, query: &ItemQuery) -> Result<ItemPage, Error> {
        use sqlx::Row;

        let mut snapshot = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let query = known_libraries::fill(&mut *snapshot, query).await?;
        let mut page_sql = query.page_sql(query.total_count);
        let rows = page_sql.build().fetch_all(&mut *snapshot).await?;
        let mut ids = Vec::with_capacity(rows.len());
        let mut total = None;
        for row in &rows {
            ids.push(ItemId::from_uuid(row.try_get::<Uuid, _>("id")?));
            if query.total_count == TotalCount::Include {
                total = Some(row.try_get::<i64, _>("total")?);
            }
        }
        let total_record_count = match (query.total_count, total) {
            (TotalCount::Skip, _) => None,
            (TotalCount::Include, Some(total)) => Some(total),
            // An empty first page means no matches, unless the page had
            // no room (`limit=0` asks for the count alone).
            (TotalCount::Include, None) if query.start_index == 0 && query.limit != Some(0) => {
                Some(0)
            }
            (TotalCount::Include, None) => {
                let mut count_sql = query.count_sql();
                let row = count_sql.build().fetch_one(&mut *snapshot).await?;
                Some(row.try_get::<i64, _>(0)?)
            }
        };
        let items = fetch_items(&mut snapshot, &ids, query.lists).await?;
        snapshot.commit().await?;
        Ok(ItemPage {
            items,
            total_record_count,
        })
    }

    /// The ids of the page of `query`, without loading the items or
    /// counting: for callers that only need to know which match.
    ///
    /// # Errors
    /// A query fails.
    pub async fn query_ids(&self, query: &ItemQuery) -> Result<Vec<ItemId>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let rows = query
            .page_sql(TotalCount::Skip)
            .build()
            .fetch_all(self.pool)
            .await?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            ids.push(ItemId::from_uuid(row.try_get::<Uuid, _>("id")?));
        }
        Ok(ids)
    }

    /// The items of the page of `query` (with the lists `query.lists`
    /// asks for), never counted and outside a snapshot: the ids, then the
    /// items as [`Self::get_many_with`] loads them, on one connection.
    /// For single-item lookups and pages whose total is not shown, where
    /// [`Self::query`]'s transaction would only add two statements; an
    /// item changed between the two reads is seen as `get_many` sees it.
    ///
    /// # Errors
    /// A query fails or a stored value is not valid.
    pub async fn query_items(&self, query: &ItemQuery) -> Result<Vec<Item>, Error> {
        use sqlx::Row;

        let mut connection = self.pool.acquire().await?;
        let query = known_libraries::fill(&mut *connection, query).await?;
        let rows = query
            .page_sql(TotalCount::Skip)
            .build()
            .fetch_all(&mut *connection)
            .await?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            ids.push(ItemId::from_uuid(row.try_get::<Uuid, _>("id")?));
        }
        if ids.is_empty() {
            // Nothing matched: no item or list statements for no ids.
            return Ok(Vec::new());
        }
        fetch_items(&mut connection, &ids, query.lists).await
    }

    /// Sets `is_locked` and stamps `date_last_saved` on every item below
    /// `folder` (its descendants, found by ancestor rows or, for a
    /// library, by top parent) in one statement; the folder itself is
    /// left alone. Returns how many items were written.
    ///
    /// # Errors
    /// The query fails.
    pub async fn lock_descendants(
        &self,
        folder: ItemId,
        is_locked: bool,
        saved: DateTime<Utc>,
    ) -> Result<u64, Error> {
        let result = sqlx::query!(
            "UPDATE items SET is_locked = $2, date_last_saved = $3
             WHERE id IN (SELECT item_id FROM item_ancestors WHERE ancestor_id = $1
                          UNION
                          SELECT id FROM items WHERE top_parent_id = $1 AND id <> $1)",
            folder.as_uuid(),
            is_locked,
            saved,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Inserts or updates `item` and its side-table rows (a side table
    /// whose data is `None` loses the item's row), in one transaction.
    /// Returns how many rows were written: 0 when nothing changed.
    ///
    /// # Errors
    /// A query fails (e.g. a link points at a missing item).
    pub async fn save(&self, item: &Item) -> Result<u64, Error> {
        self.save_many(std::slice::from_ref(item)).await
    }

    /// Saves a batch of items with their side-table rows, provider ids,
    /// values and people in one
    /// transaction, one statement per table regardless of the batch size.
    /// Rows equal to the stored ones are not rewritten, so saving unchanged
    /// items writes nothing; returns how many rows were written. Ids must
    /// be distinct; items may link to each other in any order.
    ///
    /// # Errors
    /// A query fails (e.g. a link points at a missing item, or an id is
    /// repeated).
    pub async fn save_many(&self, items: &[Item]) -> Result<u64, Error> {
        let mut transaction = self.pool.begin().await?;
        let mut written = item_columns::save_item_rows(&mut transaction, items).await?;
        written += item_side_rows::save_side_rows(&mut transaction, items).await?;
        written += item_lists::save_item_lists(&mut transaction, items).await?;
        transaction.commit().await?;
        Ok(written)
    }

    /// Saves `item` as a new item unless its id is taken, then returns
    /// false and writes nothing. Of two creations of one id at once, one
    /// wins: the check and the write hold a lock on the id.
    ///
    /// # Errors
    /// A query fails (e.g. a link points at a missing item).
    pub async fn create(&self, item: &Item) -> Result<bool, Error> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text, 0))",
            item.id.as_uuid(),
        )
        .execute(&mut *transaction)
        .await?;
        let taken = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM items WHERE id = $1) AS "taken!""#,
            item.id.as_uuid(),
        )
        .fetch_one(&mut *transaction)
        .await?;
        if taken {
            return Ok(false);
        }
        let items = std::slice::from_ref(item);
        item_columns::save_item_rows(&mut transaction, items).await?;
        item_side_rows::save_side_rows(&mut transaction, items).await?;
        item_lists::save_item_lists(&mut transaction, items).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// Makes the item's stored images match `item.images` (and nothing
    /// else of the item); returns how many rows were written.
    ///
    /// # Errors
    /// The query fails.
    pub async fn save_images(&self, item: &Item) -> Result<u64, Error> {
        let mut connection = self.pool.acquire().await?;
        let ids = [item.id.as_uuid()];
        item_images::save_images(&mut connection, &ids, std::slice::from_ref(item)).await
    }

    /// Replaces the stored streams, chapters and attachments of each item
    /// in `batch` (what a probe found), in one transaction; returns how
    /// many rows were deleted and written.
    ///
    /// # Errors
    /// A query fails (e.g. an item is missing).
    pub async fn save_media(&self, batch: &[&ItemMedia]) -> Result<u64, Error> {
        let mut transaction = self.pool.begin().await?;
        let written = item_media::save_media(&mut transaction, batch).await?;
        transaction.commit().await?;
        Ok(written)
    }

    /// Replaces the stored keyframes of the probed items in `batch`;
    /// returns how many rows were deleted and written.
    ///
    /// # Errors
    /// A query fails.
    pub async fn save_keyframes(&self, batch: &[&ItemKeyframes]) -> Result<u64, Error> {
        let mut transaction = self.pool.begin().await?;
        let written = item_keyframes::save(&mut transaction, batch).await?;
        transaction.commit().await?;
        Ok(written)
    }

    /// The stored keyframes of `item`, if its file has an index of them.
    ///
    /// # Errors
    /// The query fails.
    pub async fn keyframes_of(&self, item: ItemId) -> Result<Option<KeyframeData>, Error> {
        let mut connection = self.pool.acquire().await?;
        item_keyframes::load(&mut connection, item).await
    }

    /// Sets the pictures of `item`'s chapters, by index (`None` clears
    /// one), where the stored chapter still starts where `chapters` say
    /// (a probe meanwhile may have moved them); returns how many chapters
    /// changed.
    ///
    /// # Errors
    /// The query fails.
    ///
    /// # Panics
    /// More chapters than an `i32` counts (a broken probe).
    pub async fn save_chapter_images(
        &self,
        item: ItemId,
        chapters: &[Chapter],
    ) -> Result<u64, Error> {
        let mut indexes = Vec::new();
        let mut starts = Vec::new();
        let mut paths = Vec::new();
        let mut dates = Vec::new();
        for (index, chapter) in chapters.iter().enumerate() {
            indexes.push(i32::try_from(index).expect("a chapter count fits in i32"));
            starts.push(chapter.start_position_ticks);
            paths.push(chapter.image.as_ref().map(|image| image.path.clone()));
            dates.push(chapter.image.as_ref().map(|image| image.date_modified));
        }
        let result = sqlx::query!(
            "UPDATE chapters SET image_path = changed.path, image_date_modified = changed.date
             FROM UNNEST($2::int4[], $3::int8[], $4::text[], $5::timestamptz[])
                  AS changed (chapter_index, start, path, date)
             WHERE chapters.item_id = $1 AND chapters.chapter_index = changed.chapter_index
               AND chapters.start_position_ticks = changed.start
               AND (chapters.image_path IS DISTINCT FROM changed.path
                    OR chapters.image_date_modified IS DISTINCT FROM changed.date)",
            item.as_uuid(),
            &indexes,
            &starts,
            &paths as &[Option<String>],
            &dates as &[Option<DateTime<Utc>>],
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Clears the pictures of `item`'s chapters (their file changed).
    ///
    /// # Errors
    /// The query fails.
    pub async fn clear_chapter_images(&self, item: ItemId) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE chapters SET image_path = NULL, image_date_modified = NULL
             WHERE item_id = $1 AND image_path IS NOT NULL",
            item.as_uuid(),
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// The picture of `item`'s chapter at `index`
    /// (`ChapterManager.GetChapter`).
    ///
    /// # Errors
    /// The query fails.
    pub async fn chapter_image(
        &self,
        item: ItemId,
        index: usize,
    ) -> Result<Option<ChapterImage>, Error> {
        let Ok(index) = i32::try_from(index) else {
            return Ok(None);
        };
        let row = sqlx::query!(
            "SELECT image_path, image_date_modified FROM chapters
             WHERE item_id = $1 AND chapter_index = $2",
            item.as_uuid(),
            index,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(|row| item_media::chapter_image(row.image_path, row.image_date_modified)))
    }

    /// The stored streams, chapters and attachments of `ids` (empty for an
    /// item without any), by id.
    ///
    /// # Errors
    /// A query fails.
    pub async fn media_of(&self, ids: &[ItemId]) -> Result<HashMap<ItemId, ItemMedia>, Error> {
        let mut connection = self.pool.acquire().await?;
        item_media::load_media(&mut connection, ids).await
    }

    /// Deletes the item (and, by cascade, its children, side rows and
    /// links). Returns whether it existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: ItemId) -> Result<bool, Error> {
        let result = sqlx::query!("DELETE FROM items WHERE id = $1", id.as_uuid())
            .execute(self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Deletes these items (and, by cascade, their children, extras, side
    /// rows and links). Returns how many of them existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_many(&self, ids: &[ItemId]) -> Result<u64, Error> {
        let ids: Vec<Uuid> = ids.iter().map(|id| id.as_uuid()).collect();
        let result = sqlx::query!("DELETE FROM items WHERE id = ANY($1)", &ids)
            .execute(self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// The ids of a library's items: its collection folder and every item
    /// with it as top parent.
    ///
    /// # Errors
    /// The query fails.
    pub async fn library_item_ids(&self, library: ItemId) -> Result<Vec<ItemId>, Error> {
        let ids = sqlx::query_scalar!(
            "SELECT id FROM items WHERE id = $1 OR top_parent_id = $1",
            library.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(ids.into_iter().map(ItemId::from_uuid).collect())
    }

    /// The ids of every stored `CollectionFolder` (library folder item).
    ///
    /// # Errors
    /// The query fails.
    pub async fn collection_folder_ids(&self) -> Result<Vec<ItemId>, Error> {
        let ids = sqlx::query_scalar!("SELECT id FROM items WHERE kind = 'CollectionFolder'")
            .fetch_all(self.pool)
            .await?;
        Ok(ids.into_iter().map(ItemId::from_uuid).collect())
    }

    /// Sets the item's ancestors (`ancestors[0]` is the direct parent,
    /// then upwards) and moves its whole subtree along, in one statement.
    /// Rows already right are not rewritten; returns how many were written.
    /// `ancestors` must not contain the item or one of its descendants.
    ///
    /// # Errors
    /// A query fails (e.g. an ancestor does not exist).
    pub async fn set_ancestors(&self, id: ItemId, ancestors: &[ItemId]) -> Result<u64, Error> {
        item_ancestors::move_subtree_rows(self.pool, id, ancestors).await
    }

    /// Sets the ancestors of a batch of items in one statement, writing
    /// only rows that change. Only the items' own rows: when a folder with
    /// children gets a new parent, use [`Self::set_ancestors`] for it.
    /// Returns how many rows were written.
    ///
    /// # Errors
    /// The query fails (e.g. an ancestor does not exist, or an item or an
    /// ancestor within one list is repeated).
    pub async fn save_ancestors(&self, batch: &[ItemAncestors]) -> Result<u64, Error> {
        item_ancestors::save_ancestor_rows(self.pool, batch).await
    }

    /// Every ancestor of any of `ids`, once each.
    ///
    /// # Errors
    /// The query fails.
    pub async fn ancestors_of(&self, ids: &[ItemId]) -> Result<Vec<ItemId>, Error> {
        let ids: Vec<Uuid> = ids.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query_scalar!(
            "SELECT DISTINCT ancestor_id FROM item_ancestors WHERE item_id = ANY($1)",
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// Whether an item of `kind` has the provider id `provider`
    /// (case-insensitive) with `value` (case-insensitive, as Jellyfin
    /// compares them).
    ///
    /// # Errors
    /// The query fails.
    pub async fn has_provider_id(
        &self,
        kind: ItemKind,
        provider: &str,
        value: &str,
    ) -> Result<bool, Error> {
        let found = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM items i JOIN item_provider_ids p ON p.item_id = i.id
                 WHERE i.kind = $1 AND lower(p.provider) = lower($2)
                   AND lower(p.value) = lower($3)) AS "found!""#,
            kind.as_str(),
            provider,
            value,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(found)
    }

    /// The provider ids of item `id` alone (empty for an unknown item),
    /// for a caller that needs no more of it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn provider_ids_of(&self, id: ItemId) -> Result<ProviderIds, Error> {
        let rows = sqlx::query!(
            "SELECT provider, value FROM item_provider_ids WHERE item_id = $1 ORDER BY provider",
            id.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        let mut ids = ProviderIds::default();
        for row in rows {
            ids.set(&row.provider, &row.value);
        }
        Ok(ids)
    }

    /// Everything under the item: its descendants and the extras of it
    /// and of them (`GetRecursiveChildren` with the extras).
    ///
    /// # Errors
    /// The query fails.
    pub async fn descendants(&self, id: ItemId) -> Result<Vec<ItemId>, Error> {
        let rows = sqlx::query_scalar!(
            r#"WITH below AS (SELECT item_id AS id FROM item_ancestors WHERE ancestor_id = $1)
               SELECT id AS "id!" FROM below
               UNION
               SELECT e.id FROM items e
               WHERE e.owner_id = $1 OR e.owner_id IN (SELECT id FROM below)"#,
            id.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// The media items (not folders, placeholders or extras) at `paths`,
    /// by path; one per path. Another version's file gives the item it
    /// is a version of (ADR 0080).
    ///
    /// # Errors
    /// The query fails.
    pub async fn media_ids_at_paths(
        &self,
        paths: &[String],
    ) -> Result<HashMap<String, ItemId>, Error> {
        let rows = sqlx::query!(
            r#"SELECT DISTINCT ON (path) path AS "path!", coalesce(owner_id, id) AS "id!"
               FROM items
               WHERE path = ANY($1) AND NOT is_folder AND NOT is_virtual
                 AND extra_type IS NULL
               ORDER BY path, owner_id NULLS FIRST, id"#,
            paths,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.path, ItemId::from_uuid(row.id)))
            .collect())
    }

    /// The items whose path is `folder` or below it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn ids_under_path(&self, folder: &str) -> Result<Vec<ItemId>, Error> {
        let folder_name = folder.trim_end_matches('/');
        let prefix = format!("{folder_name}/");
        // The paths starting with `<folder>/` sort, byte by byte, from it
        // up to `<folder>0` ('0' follows '/'): a range the pattern
        // operators take to `items_path` (text_pattern_ops), with any
        // parameter, where `starts_with` and LIKE need a known value.
        let after = format!("{folder_name}0");
        let rows = sqlx::query_scalar!(
            r#"SELECT id AS "id!" FROM items WHERE path = $1
             UNION
             SELECT id FROM items WHERE path ~>=~ $2 AND path ~<~ $3"#,
            folder_name,
            prefix,
            after,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// The item's ancestors, direct parent first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn ancestors(&self, id: ItemId) -> Result<Vec<ItemId>, Error> {
        let rows = sqlx::query!(
            "SELECT ancestor_id FROM item_ancestors WHERE item_id = $1 ORDER BY depth",
            id.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ItemId::from_uuid(row.ancestor_id))
            .collect())
    }
}

/// The items with these ids, in the order given (`queries/item_get.sql`),
/// with the provider ids, values and people `lists` asks for.
pub(crate) async fn fetch_items(
    connection: &mut PgConnection,
    ids: &[ItemId],
    lists: ItemLists,
) -> Result<Vec<Item>, Error> {
    // Each item once (the query joins the ids, so a repeated id would
    // repeat its row), in the order given.
    let mut seen = HashSet::with_capacity(ids.len());
    let mut unique = Vec::with_capacity(ids.len());
    for id in ids {
        if seen.insert(*id) {
            unique.push(id.as_uuid());
        }
    }
    let ids = unique;
    let rows = sqlx::query_file_as!(ItemRow, "queries/item_get.sql", &ids)
        .fetch_all(&mut *connection)
        .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(Item::try_from(row)?);
    }
    item_lists::load_item_lists(connection, &mut items, lists).await?;
    Ok(items)
}
