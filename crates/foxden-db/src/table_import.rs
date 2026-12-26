//! `TableImport`: a backup's tables put back in one transaction (ADR
//! 0029): every table emptied, each refilled from `COPY` text with
//! referenced tables first, identity sequences moved past the rows.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use sqlx::AssertSqlSafe;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::Transaction;
use tokio::io::AsyncRead;

use crate::Error;
use crate::database;
use crate::table_export;

/// The restore's transaction; nothing changes until `commit`.
pub struct TableImport {
    transaction: Transaction<'static, Postgres>,
    tables: Vec<String>,
}

impl std::fmt::Debug for TableImport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TableImport")
            .field("tables", &self.tables)
            .finish_non_exhaustive()
    }
}

impl TableImport {
    /// Starts the transaction and empties every table but the migration
    /// record.
    ///
    /// # Errors
    /// A statement fails.
    pub async fn begin(pool: &PgPool) -> Result<Self, Error> {
        let mut transaction = pool.begin().await?;
        database::lift_request_limits(&mut transaction).await?;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables
             WHERE schemaname = current_schema() AND tablename <> '_sqlx_migrations'
             ORDER BY tablename",
        )
        .fetch_all(&mut *transaction)
        .await?;
        if !tables.is_empty() {
            let list: Vec<String> = tables
                .iter()
                .map(|table| table_export::quote_identifier(table))
                .collect();
            let statement = format!("TRUNCATE {} RESTART IDENTITY CASCADE", list.join(", "));
            // Identifiers come from the catalog, quoted.
            sqlx::query(AssertSqlSafe(statement))
                .execute(&mut *transaction)
                .await?;
        }
        Ok(Self {
            transaction,
            tables,
        })
    }

    /// The schema's tables, each after the tables its foreign keys
    /// reference (references to itself aside), names breaking ties.
    ///
    /// # Errors
    /// The query fails.
    pub async fn tables_in_order(&mut self) -> Result<Vec<String>, Error> {
        let references: Vec<(String, String)> = sqlx::query_as(
            "SELECT child.relname::text, parent.relname::text
             FROM pg_constraint c
             JOIN pg_class child ON child.oid = c.conrelid
             JOIN pg_class parent ON parent.oid = c.confrelid
             JOIN pg_namespace n ON n.oid = child.relnamespace
             WHERE c.contype = 'f' AND n.nspname = current_schema()",
        )
        .fetch_all(&mut *self.transaction)
        .await?;
        Ok(dependency_order(&self.tables, &references))
    }

    /// Fills `table` from `COPY` text read from `source`; returns the rows.
    ///
    /// # Errors
    /// The data does not fit the table, or reading fails.
    pub async fn copy_in<R: AsyncRead + Unpin>(
        &mut self,
        table: &str,
        source: R,
    ) -> Result<u64, Error> {
        let statement = format!("COPY {} FROM STDIN", table_export::quote_identifier(table));
        let mut copy = self.transaction.copy_in_raw(&statement).await?;
        copy.read_from(source).await?;
        Ok(copy.finish().await?)
    }

    /// Moves each identity or serial column's sequence past its table's
    /// largest value, then commits.
    ///
    /// # Errors
    /// A statement fails; nothing is changed then.
    pub async fn commit(mut self) -> Result<(), Error> {
        advance_sequences(&mut self.transaction).await?;
        self.transaction.commit().await?;
        Ok(())
    }
}

/// Moves each identity or serial column's sequence past its table's
/// largest value (after rows were copied in with their own ids).
///
/// # Errors
/// A statement fails.
pub(crate) async fn advance_sequences(
    transaction: &mut Transaction<'static, Postgres>,
) -> Result<(), Error> {
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text FROM information_schema.columns
             WHERE table_schema = current_schema()
               AND (is_identity = 'YES' OR column_default LIKE 'nextval(%')",
    )
    .fetch_all(&mut **transaction)
    .await?;
    for (table, column) in columns {
        let statement = format!(
            "SELECT setval(pg_get_serial_sequence($1, $2), COALESCE(MAX({column}), 0) + 1, false) FROM {table}",
            column = table_export::quote_identifier(&column),
            table = table_export::quote_identifier(&table),
        );
        // Identifiers come from the catalog, quoted.
        sqlx::query(AssertSqlSafe(statement))
            .bind(table_export::quote_identifier(&table))
            .bind(&column)
            .execute(&mut **transaction)
            .await?;
    }
    Ok(())
}

/// `tables` with every table after the ones it references (child, parent
/// pairs); a cycle's tables come last, in name order.
fn dependency_order(tables: &[String], references: &[(String, String)]) -> Vec<String> {
    let mut parents: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for table in tables {
        parents.entry(table.as_str()).or_default();
    }
    for (child, parent) in references {
        if child != parent
            && let Some(set) = parents.get_mut(child.as_str())
            && tables.contains(parent)
        {
            set.insert(parent.as_str());
        }
    }
    let mut ordered: Vec<String> = Vec::new();
    while !parents.is_empty() {
        let ready: Vec<&str> = parents
            .iter()
            .filter(|(_, needed)| {
                needed
                    .iter()
                    .all(|parent| ordered.iter().any(|done| done == parent))
            })
            .map(|(table, _)| *table)
            .collect();
        if ready.is_empty() {
            ordered.extend(parents.keys().map(|table| (*table).to_owned()));
            break;
        }
        for table in ready {
            parents.remove(table);
            ordered.push(table.to_owned());
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parents_come_first() {
        let tables: Vec<String> = ["user_data", "items", "users", "libraries"]
            .map(str::to_owned)
            .to_vec();
        let references = [
            ("user_data", "users"),
            ("user_data", "items"),
            ("items", "libraries"),
            ("items", "items"),
        ]
        .map(|(child, parent)| (child.to_owned(), parent.to_owned()));
        let ordered = dependency_order(&tables, &references);
        let position = |name: &str| {
            ordered
                .iter()
                .position(|table| table == name)
                .expect("listed")
        };
        assert!(position("libraries") < position("items"), "{ordered:?}");
        assert!(
            position("items") < position("user_data") && position("users") < position("user_data"),
            "{ordered:?}"
        );
        assert_eq!(ordered.len(), 4, "each once");
    }
}
