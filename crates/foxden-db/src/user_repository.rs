//! `UserRepository`: users as authorization needs them.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::UserAccess;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::UserDetails;
use crate::user_access_row::UserAccessRow;
use crate::user_details::UserDetailsRow;

/// A user's id and name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserName {
    pub id: Uuid,
    pub username: String,
}

/// A user to create.
#[derive(Debug, Clone)]
pub struct NewUser<'a> {
    pub id: Uuid,
    pub username: &'a str,
    /// .NET `ToUpperInvariant` of the name (`foxden_core::normalize_username`).
    pub normalized_username: &'a str,
    pub authentication_provider_id: &'a str,
    pub password_reset_provider_id: &'a str,
    /// Also grants content deletion and remote control of other users, as
    /// the first user gets in Jellyfin's `InitializeAsync`.
    pub administrator: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct UserRepository<'pool> {
    pub(crate) pool: &'pool PgPool,
}

impl<'pool> UserRepository<'pool> {
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Creates `user` only when there is no user yet (one statement, so two
    /// wizards racing cannot both create one). Returns whether it was created.
    ///
    /// # Errors
    /// The query fails.
    pub async fn create_if_none(&self, user: &NewUser<'_>) -> Result<bool, Error> {
        let result = sqlx::query!(
            "INSERT INTO users (id, username, normalized_username, authentication_provider_id,
                                password_reset_provider_id, is_administrator,
                                enable_content_deletion, enable_remote_control_of_other_users)
             SELECT $1, $2, $3, $4, $5, $6, $6, $6
             WHERE NOT EXISTS (SELECT 1 FROM users)
             ON CONFLICT DO NOTHING",
            user.id,
            user.username,
            user.normalized_username,
            user.authentication_provider_id,
            user.password_reset_provider_id,
            user.administrator,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// The first user created (Jellyfin `GetFirstUser`; its query has no
    /// order, which is creation order in SQLite).
    ///
    /// # Errors
    /// The query fails.
    pub async fn first(&self) -> Result<Option<UserName>, Error> {
        let user = sqlx::query_as!(
            UserName,
            "SELECT id, username FROM users ORDER BY internal_id LIMIT 1"
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(user)
    }

    /// Whether another user already has this normalized name.
    ///
    /// # Errors
    /// The query fails.
    pub async fn name_taken(&self, normalized_username: &str, except: Uuid) -> Result<bool, Error> {
        let taken = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM users WHERE normalized_username = $1 AND id <> $2) AS "taken!""#,
            normalized_username,
            except,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(taken)
    }

    /// Renames a user. Returns whether the user exists.
    ///
    /// # Errors
    /// The query fails (e.g. the name is taken).
    pub async fn rename(
        &self,
        id: Uuid,
        username: &str,
        normalized_username: &str,
    ) -> Result<bool, Error> {
        let result = sqlx::query!(
            "UPDATE users SET username = $2, normalized_username = $3 WHERE id = $1",
            id,
            username,
            normalized_username,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Stores a password hash string (`None`: no password). Returns whether
    /// the user exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_password_hash(&self, id: Uuid, hash: Option<&str>) -> Result<bool, Error> {
        let result = sqlx::query!(
            "UPDATE users SET password_hash = $2 WHERE id = $1",
            id,
            hash
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// The stored password hash string of a user.
    ///
    /// # Errors
    /// The query fails.
    pub async fn password_hash(&self, id: Uuid) -> Result<Option<String>, Error> {
        let hash = sqlx::query_scalar!("SELECT password_hash FROM users WHERE id = $1", id)
            .fetch_optional(self.pool)
            .await?;
        Ok(hash.flatten())
    }

    /// The id of the user with this normalized name (Jellyfin
    /// `GetUserByName`).
    ///
    /// # Errors
    /// The query fails.
    pub async fn id_by_normalized_name(
        &self,
        normalized_username: &str,
    ) -> Result<Option<Uuid>, Error> {
        let id = sqlx::query_scalar!(
            "SELECT id FROM users WHERE normalized_username = $1",
            normalized_username,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(id)
    }

    /// A successful login: the failed-attempt count becomes 0 and, for a
    /// new session (`now` given), last activity and last login become `now`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn record_login(&self, id: Uuid, now: Option<DateTime<Utc>>) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE users SET last_activity_date = COALESCE($2, last_activity_date),
                              last_login_date = COALESCE($2, last_login_date),
                              invalid_login_attempt_count = 0
             WHERE id = $1",
            id,
            now,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// `LogSessionActivity`'s user update: last activity becomes `now` when
    /// it is unset or more than 60 seconds older.
    ///
    /// # Errors
    /// The query fails.
    pub async fn touch_activity(&self, id: Uuid, now: DateTime<Utc>) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE users SET last_activity_date = $2
             WHERE id = $1
               AND (last_activity_date IS NULL OR last_activity_date < $2::timestamptz - interval '60 seconds')",
            id,
            now,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// A failed login, in one statement: the count goes up by one and the
    /// user is disabled when it reaches `login_attempts_before_lockout` —
    /// never an administrator (M1 review, C).
    /// Returns whether this attempt locked the user out.
    ///
    /// # Errors
    /// The query fails.
    pub async fn record_failed_login(&self, id: Uuid) -> Result<bool, Error> {
        let locked = sqlx::query_scalar!(
            r#"UPDATE users u
               SET invalid_login_attempt_count = u.invalid_login_attempt_count + 1,
                   is_disabled = u.is_disabled
                       OR (NOT u.is_administrator
                           AND u.login_attempts_before_lockout IS NOT NULL
                           AND u.invalid_login_attempt_count + 1 >= u.login_attempts_before_lockout)
               WHERE u.id = $1
               RETURNING (new.is_disabled AND NOT old.is_disabled) AS "locked!""#,
            id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(locked.unwrap_or(false))
    }

    /// Sets the user's authentication provider.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_authentication_provider(&self, id: Uuid, provider: &str) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE users SET authentication_provider_id = $2 WHERE id = $1",
            id,
            provider,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Grants or revokes administration (ADR 0063 group rules), with the
    /// content deletion and remote control an administrator gets when
    /// made; never revokes the last administrator's (the administrators
    /// are locked while counted). Returns whether it changed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_administrator(&self, id: Uuid, administrator: bool) -> Result<bool, Error> {
        let mut transaction = self.pool.begin().await?;
        let administrators =
            sqlx::query_scalar!("SELECT id FROM users WHERE is_administrator FOR UPDATE")
                .fetch_all(&mut *transaction)
                .await?;
        if !administrator && administrators == [id] {
            return Ok(false);
        }
        let changed = sqlx::query!(
            "UPDATE users SET is_administrator = $2, enable_content_deletion = $2,
                              enable_remote_control_of_other_users = $2
             WHERE id = $1 AND is_administrator <> $2",
            id,
            administrator,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Sets (or with `None` clears) the user's profile image; returns
    /// whether the user exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_profile_image(
        &self,
        id: Uuid,
        image: Option<(&str, DateTime<Utc>)>,
    ) -> Result<bool, Error> {
        let (path, modified) = image.map_or((None, None), |(path, modified)| {
            (Some(path), Some(modified))
        });
        let result = sqlx::query!(
            "UPDATE users SET profile_image_path = $2, profile_image_modified = $3 WHERE id = $1",
            id,
            path,
            modified,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Full details of these users (in creation order), in one query
    /// whatever their number.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn details(&self, ids: &[Uuid]) -> Result<Vec<UserDetails>, Error> {
        let rows = sqlx::query_file_as!(UserDetailsRow, "queries/user_details.sql", ids)
            .fetch_all(self.pool)
            .await?;
        rows.into_iter().map(UserDetails::try_from).collect()
    }

    /// All user ids, in creation order.
    ///
    /// # Errors
    /// The query fails.
    pub async fn all_ids(&self) -> Result<Vec<Uuid>, Error> {
        let ids = sqlx::query_scalar!("SELECT id FROM users ORDER BY internal_id")
            .fetch_all(self.pool)
            .await?;
        Ok(ids)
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
