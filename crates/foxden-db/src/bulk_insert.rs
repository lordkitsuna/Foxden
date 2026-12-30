//! `BulkInsert`: rows copied into an empty database in one transaction
//! (the Jellyfin importer, ADR 0059). Unlike `TableImport` nothing is
//! emptied first, and each table gets only the columns it is given (the
//! rest take their defaults; row triggers run as for inserts).

use std::fmt;

use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::Transaction;

use foxden_core::Item;

use crate::CopyRows;
use crate::Error;
use crate::ItemAncestors;
use crate::ItemKeyframes;
use crate::ItemMedia;
use crate::database;
use crate::item_ancestors;
use crate::item_columns;
use crate::item_keyframes;
use crate::item_lists;
use crate::item_media;
use crate::item_side_rows;
use crate::table_export;
use crate::table_import;

/// The import's transaction; nothing is visible until `commit`.
pub struct BulkInsert {
    transaction: Transaction<'static, Postgres>,
}

impl fmt::Debug for BulkInsert {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("BulkInsert").finish_non_exhaustive()
    }
}

impl BulkInsert {
    /// Starts the transaction.
    ///
    /// # Errors
    /// The database cannot be reached.
    pub async fn begin(pool: &PgPool) -> Result<Self, Error> {
        let mut transaction = pool.begin().await?;
        database::lift_request_limits(&mut transaction).await?;
        Ok(Self { transaction })
    }

    /// Whether the server holds no users, libraries or items (what an
    /// import may go into).
    ///
    /// # Errors
    /// The query fails.
    pub async fn target_is_empty(&mut self) -> Result<bool, Error> {
        let empty: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM users)
                AND NOT EXISTS (SELECT 1 FROM libraries)
                AND NOT EXISTS (SELECT 1 FROM items)",
        )
        .fetch_one(&mut *self.transaction)
        .await?;
        Ok(empty)
    }

    /// Copies `rows` into their table; returns how many went in.
    ///
    /// # Errors
    /// A row does not fit the table (a type, a check, a missing
    /// reference), or the copy fails.
    pub async fn copy(&mut self, rows: &CopyRows) -> Result<u64, Error> {
        if rows.is_empty() {
            return Ok(0);
        }
        let columns: Vec<String> = rows
            .columns()
            .iter()
            .map(|column| table_export::quote_identifier(column))
            .collect();
        let statement = format!(
            "COPY {} ({}) FROM STDIN",
            table_export::quote_identifier(rows.table()),
            columns.join(", ")
        );
        // Identifiers are the caller's constants, quoted.
        let mut copy = self.transaction.copy_in_raw(&statement).await?;
        copy.send(rows.as_text().as_bytes()).await?;
        Ok(copy.finish().await?)
    }

    /// Saves `items` with their side tables, values and people, as
    /// `ItemRepository::save_many` does; returns the rows written.
    ///
    /// # Errors
    /// A query fails (e.g. a link points at a missing item).
    pub async fn save_items(&mut self, items: &[Item]) -> Result<u64, Error> {
        let mut written = item_columns::save_item_rows(&mut self.transaction, items).await?;
        written += item_side_rows::save_side_rows(&mut self.transaction, items).await?;
        written += item_lists::save_item_lists(&mut self.transaction, items).await?;
        Ok(written)
    }

    /// Stores the loudness of `items` that have one: after every item is
    /// in, as adding a track drops its album's.
    ///
    /// # Errors
    /// A query fails.
    pub async fn save_loudness(&mut self, items: &[Item]) -> Result<u64, Error> {
        item_side_rows::save_loudness(&mut self.transaction, items).await
    }

    /// Stores each item's ancestors, parent first; returns the rows
    /// written.
    ///
    /// # Errors
    /// A query fails (e.g. an ancestor is missing).
    pub async fn save_ancestors(&mut self, batch: &[ItemAncestors]) -> Result<u64, Error> {
        item_ancestors::save_ancestor_rows(&mut *self.transaction, batch).await
    }

    /// Stores each item's streams, chapters and attachments, as
    /// `ItemRepository::save_media` does; returns the rows written.
    ///
    /// # Errors
    /// A query fails (e.g. the item is missing).
    pub async fn save_media(&mut self, batch: &[&ItemMedia]) -> Result<u64, Error> {
        item_media::save_media(&mut self.transaction, batch).await
    }

    /// Stores each item's keyframes, as `ItemRepository::save_keyframes`
    /// does; returns the rows written.
    ///
    /// # Errors
    /// A query fails (e.g. the item is missing).
    pub async fn save_keyframes(&mut self, batch: &[&ItemKeyframes]) -> Result<u64, Error> {
        item_keyframes::save(&mut self.transaction, batch).await
    }

    /// Moves identity sequences past the rows, gathers the planner's
    /// statistics and commits.
    ///
    /// # Errors
    /// A statement fails; nothing is changed then.
    pub async fn commit(mut self) -> Result<(), Error> {
        table_import::advance_sequences(&mut self.transaction).await?;
        // Without statistics PostgreSQL takes the new tables for nearly
        // empty until autovacuum looks (up to a minute later) and plans
        // accordingly: the unplayed movies of 2,500 compared each with
        // every user data row (170 ms against 23). ANALYZE counts this
        // transaction's own rows, and cannot be prepared.
        sqlx::raw_sql("ANALYZE")
            .execute(&mut *self.transaction)
            .await?;
        self.transaction.commit().await?;
        Ok(())
    }
}
