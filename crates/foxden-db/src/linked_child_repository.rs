//! `LinkedChildRepository`: the `linked_children` table, the ordered
//! children of playlists and collections (ADR 0016).

use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A parent and one of its linked children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemLink {
    pub parent: ItemId,
    pub child: ItemId,
}

/// Linked children storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct LinkedChildRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LinkedChildRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The children of `parent` in order, items that are gone included.
    ///
    /// # Errors
    /// The query fails.
    pub async fn children(&self, parent: ItemId) -> Result<Vec<ItemId>, Error> {
        let ids = sqlx::query_scalar!(
            "SELECT child_id FROM linked_children WHERE parent_id = $1 ORDER BY position",
            parent.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(ids.into_iter().map(ItemId::from_uuid).collect())
    }

    /// The links of all `parents`, each parent's in order.
    ///
    /// # Errors
    /// The query fails.
    pub async fn links(&self, parents: &[ItemId]) -> Result<Vec<ItemLink>, Error> {
        let ids: Vec<Uuid> = parents.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query!(
            "SELECT parent_id, child_id FROM linked_children
             WHERE parent_id = ANY($1) ORDER BY parent_id, position",
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ItemLink {
                parent: ItemId::from_uuid(row.parent_id),
                child: ItemId::from_uuid(row.child_id),
            })
            .collect())
    }

    /// Makes `children` the children of `parent`, in this order (the first
    /// of any repeated id counts).
    ///
    /// # Errors
    /// The query fails (e.g. `parent` is not an item).
    pub async fn set_children(&self, parent: ItemId, children: &[ItemId]) -> Result<(), Error> {
        let ids: Vec<Uuid> = children.iter().map(|id| id.as_uuid()).collect();
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "DELETE FROM linked_children WHERE parent_id = $1",
            parent.as_uuid(),
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO linked_children (parent_id, position, child_id)
             SELECT $1, (row_number() OVER (ORDER BY first_position))::integer - 1, child_id
             FROM (SELECT child_id, min(position) AS first_position
                   FROM UNNEST($2::uuid[]) WITH ORDINALITY AS given (child_id, position)
                   GROUP BY child_id) AS distinct_children",
            parent.as_uuid(),
            &ids,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}
