//! `UserRepository`: users as authorization needs them.

use jf_core::UserAccess;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::user_access_row::UserAccessRow;

#[derive(Debug, Clone, Copy)]
pub struct UserRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> UserRepository<'pool> {
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The user's permissions and schedules, in one query.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn access(&self, id: Uuid) -> Result<Option<UserAccess>, Error> {
        let row = sqlx::query_file_as!(UserAccessRow, "queries/user_access.sql", id)
            .fetch_optional(self.pool)
            .await?;
        row.map(UserAccess::try_from).transpose()
    }
}
