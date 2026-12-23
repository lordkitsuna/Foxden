//! `LibraryRepository`: the `libraries` table (ADR 0014).

use foxden_core::ItemId;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// How a rename ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameOutcome {
    Renamed,
    /// No library has the id.
    NotFound,
    /// Another library has the new name.
    NameTaken,
}

/// A `libraries` row as read.
struct LibraryRow {
    id: Uuid,
    name: String,
    library_type: Option<String>,
    options: Value,
}

impl TryFrom<LibraryRow> for Library {
    type Error = Error;

    fn try_from(row: LibraryRow) -> Result<Self, Error> {
        Ok(Self {
            id: ItemId::from_uuid(row.id),
            name: row.name,
            library_type: row
                .library_type
                .as_deref()
                .map(str::parse::<LibraryType>)
                .transpose()?,
            options: serde_json::from_value(row.options)?,
        })
    }
}

/// Library storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct LibraryRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LibraryRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Every library, shared and owned, by name (ordinal).
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn all(&self) -> Result<Vec<Library>, Error> {
        let rows = sqlx::query_as!(
            LibraryRow,
            r#"SELECT id, name, library_type, options FROM libraries ORDER BY name COLLATE "C""#
        )
        .fetch_all(self.pool)
        .await?;
        let mut libraries = Vec::with_capacity(rows.len());
        for row in rows {
            libraries.push(Library::try_from(row)?);
        }
        Ok(libraries)
    }

    /// The shared libraries (Jellyfin's virtual folders: those an
    /// administrator manages and scans), by name (ordinal).
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn shared(&self) -> Result<Vec<Library>, Error> {
        let rows = sqlx::query_as!(
            LibraryRow,
            r#"SELECT id, name, library_type, options FROM libraries
               WHERE owner_id IS NULL ORDER BY name COLLATE "C""#
        )
        .fetch_all(self.pool)
        .await?;
        let mut libraries = Vec::with_capacity(rows.len());
        for row in rows {
            libraries.push(Library::try_from(row)?);
        }
        Ok(libraries)
    }

    /// The libraries `owner` owns, by name (ordinal).
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn owned_by(&self, owner: Uuid) -> Result<Vec<Library>, Error> {
        let rows = sqlx::query_as!(
            LibraryRow,
            r#"SELECT id, name, library_type, options FROM libraries
               WHERE owner_id = $1 ORDER BY name COLLATE "C""#,
            owner,
        )
        .fetch_all(self.pool)
        .await?;
        let mut libraries = Vec::with_capacity(rows.len());
        for row in rows {
            libraries.push(Library::try_from(row)?);
        }
        Ok(libraries)
    }

    /// The library with `id` (shared or owned), or `None`.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn get(&self, id: ItemId) -> Result<Option<Library>, Error> {
        let row = sqlx::query_as!(
            LibraryRow,
            "SELECT id, name, library_type, options FROM libraries WHERE id = $1",
            id.as_uuid(),
        )
        .fetch_optional(self.pool)
        .await?;
        row.map(Library::try_from).transpose()
    }

    /// The shared library with `id`, or `None` (also for a user's own).
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn get_shared(&self, id: ItemId) -> Result<Option<Library>, Error> {
        let row = sqlx::query_as!(
            LibraryRow,
            "SELECT id, name, library_type, options FROM libraries
             WHERE id = $1 AND owner_id IS NULL",
            id.as_uuid(),
        )
        .fetch_optional(self.pool)
        .await?;
        row.map(Library::try_from).transpose()
    }

    /// The shared library named exactly `name`, or `None`.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn by_name(&self, name: &str) -> Result<Option<Library>, Error> {
        let row = sqlx::query_as!(
            LibraryRow,
            "SELECT id, name, library_type, options FROM libraries
             WHERE name = $1 AND owner_id IS NULL",
            name,
        )
        .fetch_optional(self.pool)
        .await?;
        row.map(Library::try_from).transpose()
    }

    /// Adds `library`. Returns `false`, changing nothing, when its id or
    /// name is taken.
    ///
    /// # Errors
    /// The query fails (e.g. an empty name).
    pub async fn insert(&self, library: &Library) -> Result<bool, Error> {
        let result = sqlx::query!(
            "INSERT INTO libraries (id, name, library_type, options) VALUES ($1, $2, $3, $4)
             ON CONFLICT DO NOTHING",
            library.id.as_uuid(),
            library.name,
            library.library_type.map(LibraryType::as_str),
            serde_json::to_value(&library.options)?,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Adds `library`, owned by `owner`. Returns `false`, changing
    /// nothing, when its id or one of the owner's names is taken.
    ///
    /// # Errors
    /// The query fails (e.g. an empty name or an unknown owner).
    pub async fn insert_owned(&self, library: &Library, owner: Uuid) -> Result<bool, Error> {
        let result = sqlx::query!(
            "INSERT INTO libraries (id, name, library_type, options, owner_id)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT DO NOTHING",
            library.id.as_uuid(),
            library.name,
            library.library_type.map(LibraryType::as_str),
            serde_json::to_value(&library.options)?,
            owner,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Renames the library; its id stays (ADR 0014).
    ///
    /// # Errors
    /// The query fails (e.g. an empty name).
    pub async fn rename(&self, id: ItemId, new_name: &str) -> Result<RenameOutcome, Error> {
        let row = sqlx::query!(
            r#"WITH renamed AS (
                   UPDATE libraries SET name = $2
                   WHERE id = $1
                       AND NOT EXISTS (
                           SELECT 1 FROM libraries other
                           WHERE other.name = $2 AND other.id <> $1
                               AND other.owner_id IS NOT DISTINCT FROM libraries.owner_id
                       )
                   RETURNING 1
               )
               SELECT EXISTS (SELECT 1 FROM renamed) AS "renamed!",
                   EXISTS (SELECT 1 FROM libraries WHERE id = $1) AS "found!""#,
            id.as_uuid(),
            new_name,
        )
        .fetch_one(self.pool)
        .await;
        // Two renames to one name at once both pass the check; the unique
        // index stops the second.
        let row = match row {
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
                return Ok(RenameOutcome::NameTaken);
            }
            row => row?,
        };
        Ok(match (row.renamed, row.found) {
            (true, _) => RenameOutcome::Renamed,
            (false, false) => RenameOutcome::NotFound,
            (false, true) => RenameOutcome::NameTaken,
        })
    }

    /// Replaces the library's options. Returns whether it exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update_options(
        &self,
        id: ItemId,
        options: &LibraryOptions,
    ) -> Result<bool, Error> {
        let result = sqlx::query!(
            "UPDATE libraries SET options = $2 WHERE id = $1",
            id.as_uuid(),
            serde_json::to_value(options)?,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Removes the library. Returns whether it existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: ItemId) -> Result<bool, Error> {
        let result = sqlx::query!("DELETE FROM libraries WHERE id = $1", id.as_uuid())
            .execute(self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}
