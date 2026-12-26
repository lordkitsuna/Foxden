//! `TableExport`: every table read in one snapshot for a backup (ADR
//! 0029), each written in PostgreSQL's `COPY` text format.

use futures_util::TryStreamExt;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::Transaction;
use tokio::io::AsyncWrite;
use tokio::io::AsyncWriteExt;

use crate::Error;
use crate::database;

/// A read-only, repeatable-read transaction over the whole schema.
pub struct TableExport {
    transaction: Transaction<'static, Postgres>,
}

impl std::fmt::Debug for TableExport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TableExport")
            .finish_non_exhaustive()
    }
}

impl TableExport {
    /// Starts the snapshot.
    ///
    /// # Errors
    /// The transaction cannot start.
    pub async fn begin(pool: &PgPool) -> Result<Self, Error> {
        let mut transaction = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await?;
        // After the isolation level, which must come before any query.
        database::lift_request_limits(&mut transaction).await?;
        Ok(Self { transaction })
    }

    /// The schema's tables by name, without the migration record.
    ///
    /// # Errors
    /// The query fails.
    pub async fn tables(&mut self) -> Result<Vec<String>, Error> {
        let names = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables
             WHERE schemaname = current_schema() AND tablename <> '_sqlx_migrations'
             ORDER BY tablename",
        )
        .fetch_all(&mut *self.transaction)
        .await?;
        Ok(names)
    }

    /// The applied migration versions, in order.
    ///
    /// # Errors
    /// The query fails.
    pub async fn migrations(&mut self) -> Result<Vec<i64>, Error> {
        let versions = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *self.transaction)
            .await?;
        Ok(versions)
    }

    /// Writes `table` to `writer` as `COPY ... TO STDOUT` text; returns the
    /// bytes written.
    ///
    /// # Errors
    /// The copy or a write fails.
    pub async fn copy_out<W: AsyncWrite + Unpin>(
        &mut self,
        table: &str,
        writer: &mut W,
    ) -> Result<u64, Error> {
        let statement = format!("COPY {} TO STDOUT", quote_identifier(table));
        let mut stream = self.transaction.copy_out_raw(&statement).await?;
        let mut written = 0_u64;
        while let Some(chunk) = stream.try_next().await? {
            writer.write_all(&chunk).await.map_err(sqlx::Error::Io)?;
            written += u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        }
        Ok(written)
    }

    /// Ends the snapshot.
    ///
    /// # Errors
    /// The transaction cannot end.
    pub async fn finish(self) -> Result<(), Error> {
        self.transaction.rollback().await?;
        Ok(())
    }
}

/// A PostgreSQL identifier in double quotes.
#[must_use]
pub fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
