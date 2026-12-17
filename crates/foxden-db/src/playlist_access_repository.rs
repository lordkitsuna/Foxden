//! `PlaylistAccessRepository`: the `playlist_access` and
//! `playlist_shares` tables (ADR 0016).

use foxden_core::ItemId;
use foxden_core::PlaylistAccess;
use foxden_core::PlaylistShare;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// Playlist sharing storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct PlaylistAccessRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> PlaylistAccessRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The playlist's owner and shares, or `None` for an item that is not
    /// a playlist the server keeps.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, playlist: ItemId) -> Result<Option<PlaylistAccess>, Error> {
        let Some(row) = sqlx::query!(
            "SELECT owner_user_id, open_access FROM playlist_access WHERE playlist_id = $1",
            playlist.as_uuid(),
        )
        .fetch_optional(self.pool)
        .await?
        else {
            return Ok(None);
        };
        let shares = sqlx::query!(
            "SELECT user_id, can_edit FROM playlist_shares
             WHERE playlist_id = $1 ORDER BY position",
            playlist.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(Some(PlaylistAccess {
            owner_user_id: row.owner_user_id,
            open_access: row.open_access,
            shares: shares
                .into_iter()
                .map(|share| PlaylistShare {
                    user_id: share.user_id,
                    can_edit: share.can_edit,
                })
                .collect(),
        }))
    }

    /// Which of `playlists` `user` owns.
    ///
    /// # Errors
    /// The query fails.
    pub async fn owned_by(&self, user: Uuid, playlists: &[ItemId]) -> Result<Vec<ItemId>, Error> {
        let ids: Vec<Uuid> = playlists.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query_scalar!(
            "SELECT playlist_id FROM playlist_access
             WHERE owner_user_id = $1 AND playlist_id = ANY($2)",
            user,
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// Stores `access` for the playlist, replacing what was there.
    ///
    /// # Errors
    /// The query fails (e.g. the playlist is not an item, or a shared user
    /// does not exist).
    pub async fn save(&self, playlist: ItemId, access: &PlaylistAccess) -> Result<(), Error> {
        let users: Vec<Uuid> = access.shares.iter().map(|share| share.user_id).collect();
        let can_edit: Vec<bool> = access.shares.iter().map(|share| share.can_edit).collect();
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "INSERT INTO playlist_access (playlist_id, owner_user_id, open_access)
             VALUES ($1, $2, $3)
             ON CONFLICT (playlist_id) DO UPDATE SET
                 owner_user_id = EXCLUDED.owner_user_id,
                 open_access = EXCLUDED.open_access",
            playlist.as_uuid(),
            access.owner_user_id,
            access.open_access,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "DELETE FROM playlist_shares WHERE playlist_id = $1",
            playlist.as_uuid(),
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO playlist_shares (playlist_id, user_id, position, can_edit)
             SELECT $1, user_id, position::integer - 1, can_edit
             FROM UNNEST($2::uuid[], $3::boolean[]) WITH ORDINALITY
                 AS given (user_id, can_edit, position)",
            playlist.as_uuid(),
            &users,
            &can_edit,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}
