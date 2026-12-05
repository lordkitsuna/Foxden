//! Lookups the DTO builder makes for a page of items: how many extras of
//! each kind the items own, and which artist items carry given names.

use jf_core::ExtraType;
use jf_core::ItemId;
use uuid::Uuid;

use crate::Error;
use crate::ItemRepository;

/// How many extras of one kind an item owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraCount {
    pub owner: ItemId,
    pub extra_type: ExtraType,
    pub count: i64,
}

/// A `MusicArtist` item and its exact name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedItem {
    pub id: ItemId,
    pub name: String,
}

impl ItemRepository<'_> {
    /// The extras owned by `owners`, counted by kind (`GetExtras`).
    ///
    /// # Errors
    /// The query fails or a stored extra type is unknown.
    pub async fn extra_counts(&self, owners: &[ItemId]) -> Result<Vec<ExtraCount>, Error> {
        let owners: Vec<Uuid> = owners.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query!(
            r#"SELECT owner_id AS "owner_id!", extra_type AS "extra_type!", count(*) AS "count!"
               FROM items
               WHERE owner_id = ANY($1) AND extra_type IS NOT NULL
               GROUP BY owner_id, extra_type"#,
            &owners,
        )
        .fetch_all(self.pool)
        .await?;
        let mut counts = Vec::with_capacity(rows.len());
        for row in rows {
            counts.push(ExtraCount {
                owner: ItemId::from_uuid(row.owner_id),
                extra_type: row.extra_type.parse()?,
                count: row.count,
            });
        }
        Ok(counts)
    }

    /// The `MusicArtist` items named exactly one of `names`
    /// (`FindArtists`), ordered by name and id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn artists_named(&self, names: &[String]) -> Result<Vec<NamedItem>, Error> {
        let rows = sqlx::query!(
            "SELECT id, name FROM items WHERE kind = 'MusicArtist' AND name = ANY($1)
             ORDER BY name, id",
            names,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| NamedItem {
                id: ItemId::from_uuid(row.id),
                name: row.name,
            })
            .collect())
    }
}
