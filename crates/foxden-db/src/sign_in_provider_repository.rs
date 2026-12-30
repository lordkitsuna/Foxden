//! `SignInProviderRepository`: the `sign_in_providers` table (ADR 0063),
//! external sign-in providers, and `user_identities`, the identities
//! they vouch for linked to users.

use std::fmt;

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::NewUser;

/// A sign-in provider (its secret left out of `Debug`).
#[derive(Clone, PartialEq)]
pub struct SignInProvider {
    /// Its id (also, without dashes, its users' `AuthenticationProviderId`).
    pub id: Uuid,
    /// `Ldap` or `Oidc` (foxden-core `SignInKind`).
    pub kind: String,
    /// What the administrator and the sign-in page call it.
    pub name: String,
    /// Whether it signs people in.
    pub enabled: bool,
    /// The kind's settings (foxden-core `SignInSettings`), without the secret.
    pub settings: Value,
    /// The LDAP search account's password or the OIDC client secret.
    pub secret: Option<String>,
    /// When it was added (providers are tried oldest first).
    pub created_at: DateTime<Utc>,
}

impl fmt::Debug for SignInProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignInProvider")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("enabled", &self.enabled)
            .field("settings", &self.settings)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// A provider's fields, to create or replace one (the secret left out of
/// `Debug`). The kind is fixed at creation.
#[derive(Clone, PartialEq)]
pub struct SignInProviderSettings {
    /// `Ldap` or `Oidc`; ignored by `update`.
    pub kind: String,
    /// As [`SignInProvider`]'s.
    pub name: String,
    /// As [`SignInProvider`]'s.
    pub enabled: bool,
    /// As [`SignInProvider`]'s.
    pub settings: Value,
    /// As [`SignInProvider`]'s.
    pub secret: Option<String>,
}

impl fmt::Debug for SignInProviderSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignInProviderSettings")
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("enabled", &self.enabled)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// An identity a provider vouches for, linked to a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserIdentity {
    /// The provider vouching for it.
    pub provider_id: Uuid,
    /// That provider's name.
    pub provider_name: String,
    /// The provider's permanent id for the person.
    pub subject: String,
    /// The user it signs in as.
    pub user_id: Uuid,
    /// When it was linked.
    pub linked_at: DateTime<Utc>,
}

/// What [`SignInProviderRepository::create_linked_user`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedUserCreation {
    /// The user was made and linked.
    Created,
    /// A user of that name exists; nothing changed.
    NameTaken,
    /// The subject is linked to someone already; nothing changed.
    SubjectLinked,
}

/// An end to a user's sign-in through a provider
/// ([`SignInProviderRepository::unlink_user`]).
#[derive(Debug, Clone, Copy)]
pub struct Unlinking<'a> {
    pub provider_id: Uuid,
    pub user_id: Uuid,
    /// The provider the user gets instead (Jellyfin's default).
    pub default_provider: &'a str,
    /// The user's new local password, hashed.
    pub password_hash: &'a str,
}

/// A user whose password a provider keeps
/// ([`SignInProviderRepository::password_users`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUser {
    pub id: Uuid,
    pub username: String,
    /// Whether a local password is stored as well.
    pub has_local_password: bool,
}

/// A user given local sign-in when their provider goes
/// ([`SignInProviderRepository::release_users`]).
#[derive(Debug, Clone, Copy)]
pub struct Release<'a> {
    pub user_id: Uuid,
    /// A new local password, hashed; `None` keeps the stored one.
    pub password_hash: Option<&'a str>,
}

/// What [`SignInProviderRepository::link_user`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserLinking {
    /// Linked, and the user now signs in through the provider.
    Linked,
    /// The subject is linked to a user already; nothing changed.
    SubjectLinked,
    /// The user is linked to another subject there; nothing changed.
    UserLinked,
}

/// What [`SignInProviderRepository::unlink_own`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnUnlinking {
    /// The identity is gone.
    Unlinked,
    /// No identity at that provider.
    NotLinked,
    /// The provider keeps the user's password: left linked.
    KeepsPassword,
}

/// Reads and writes sign-in providers and linked identities.
#[derive(Debug, Clone, Copy)]
pub struct SignInProviderRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> SignInProviderRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Every provider, oldest first (the order LDAP providers are tried).
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<SignInProvider>, Error> {
        let providers = sqlx::query_as!(
            SignInProvider,
            "SELECT id, kind, name, enabled, settings, secret, created_at
             FROM sign_in_providers ORDER BY created_at, id",
        )
        .fetch_all(self.pool)
        .await?;
        Ok(providers)
    }

    /// The provider `id`, if any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, id: Uuid) -> Result<Option<SignInProvider>, Error> {
        let provider = sqlx::query_as!(
            SignInProvider,
            "SELECT id, kind, name, enabled, settings, secret, created_at
             FROM sign_in_providers WHERE id = $1",
            id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(provider)
    }

    /// Adds a provider with a new id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn create(&self, settings: &SignInProviderSettings) -> Result<SignInProvider, Error> {
        let provider = sqlx::query_as!(
            SignInProvider,
            "INSERT INTO sign_in_providers (id, kind, name, enabled, settings, secret)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, kind, name, enabled, settings, secret, created_at",
            Uuid::new_v4(),
            settings.kind,
            settings.name,
            settings.enabled,
            settings.settings,
            settings.secret,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(provider)
    }

    /// Replaces the name, state, settings and secret of provider `id`
    /// (not its kind); the provider, if it exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update(
        &self,
        id: Uuid,
        settings: &SignInProviderSettings,
    ) -> Result<Option<SignInProvider>, Error> {
        let provider = sqlx::query_as!(
            SignInProvider,
            "UPDATE sign_in_providers SET name = $2, enabled = $3, settings = $4, secret = $5
             WHERE id = $1
             RETURNING id, kind, name, enabled, settings, secret, created_at",
            id,
            settings.name,
            settings.enabled,
            settings.settings,
            settings.secret,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(provider)
    }

    /// Removes provider `id` and its linked identities; whether it
    /// existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: Uuid) -> Result<bool, Error> {
        let removed = sqlx::query!("DELETE FROM sign_in_providers WHERE id = $1", id)
            .execute(self.pool)
            .await?;
        Ok(removed.rows_affected() > 0)
    }

    /// The user `subject` of provider `provider_id` is linked to, if any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn linked_user(
        &self,
        provider_id: Uuid,
        subject: &str,
    ) -> Result<Option<Uuid>, Error> {
        let user = sqlx::query_scalar!(
            "SELECT user_id FROM user_identities WHERE provider_id = $1 AND subject = $2",
            provider_id,
            subject,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(user)
    }

    /// Links `subject` of provider `provider_id` to `user_id`. False, and
    /// nothing changed, when the subject is linked to someone (this user
    /// included: compare `linked_user` to tell) or the user already has an
    /// identity at that provider.
    ///
    /// # Errors
    /// The query fails (an unknown provider or user among others).
    pub async fn link(
        &self,
        provider_id: Uuid,
        subject: &str,
        user_id: Uuid,
    ) -> Result<bool, Error> {
        let linked = sqlx::query!(
            "INSERT INTO user_identities (provider_id, subject, user_id) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
            provider_id,
            subject,
            user_id,
        )
        .execute(self.pool)
        .await?;
        Ok(linked.rows_affected() > 0)
    }

    /// Makes `user` and links `subject` of provider `provider_id` to it,
    /// both or neither (a first sign-in, ADR 0063).
    ///
    /// # Errors
    /// The query fails.
    pub async fn create_linked_user(
        &self,
        user: &NewUser<'_>,
        provider_id: Uuid,
        subject: &str,
    ) -> Result<LinkedUserCreation, Error> {
        let mut transaction = self.pool.begin().await?;
        let created = sqlx::query!(
            "INSERT INTO users (id, username, normalized_username, authentication_provider_id,
                                password_reset_provider_id, is_administrator,
                                enable_content_deletion, enable_remote_control_of_other_users)
             VALUES ($1, $2, $3, $4, $5, $6, $6, $6)
             ON CONFLICT DO NOTHING",
            user.id,
            user.username,
            user.normalized_username,
            user.authentication_provider_id,
            user.password_reset_provider_id,
            user.administrator,
        )
        .execute(&mut *transaction)
        .await?;
        if created.rows_affected() == 0 {
            return Ok(LinkedUserCreation::NameTaken);
        }
        let linked = sqlx::query!(
            "INSERT INTO user_identities (provider_id, subject, user_id) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
            provider_id,
            subject,
            user.id,
        )
        .execute(&mut *transaction)
        .await?;
        if linked.rows_affected() == 0 {
            return Ok(LinkedUserCreation::SubjectLinked);
        }
        transaction.commit().await?;
        Ok(LinkedUserCreation::Created)
    }

    /// Links `subject` of provider `provider_id` to `user_id`, makes the
    /// provider the user's (`authentication_provider`, its id as users
    /// name it) and removes the user's local password, all or nothing (an
    /// administrator's link). Linking a user again to the subject they
    /// have is a link (the provider is made theirs again).
    ///
    /// # Errors
    /// The query fails (the user or the provider does not exist).
    pub async fn link_user(
        &self,
        provider_id: Uuid,
        subject: &str,
        user_id: Uuid,
        authentication_provider: &str,
    ) -> Result<UserLinking, Error> {
        let mut transaction = self.pool.begin().await?;
        // The user's row first, as `unlink_own` takes it: an identity it
        // removes meanwhile cannot leave them with the provider and no
        // identity.
        sqlx::query!(
            "SELECT 1 AS \"locked\" FROM users WHERE id = $1 FOR UPDATE",
            user_id
        )
        .fetch_optional(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO user_identities (provider_id, subject, user_id) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
            provider_id,
            subject,
            user_id,
        )
        .execute(&mut *transaction)
        .await?;
        let held = sqlx::query_scalar!(
            "SELECT subject FROM user_identities WHERE provider_id = $1 AND user_id = $2",
            provider_id,
            user_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        match held {
            Some(held) if held == subject => {}
            Some(_) => return Ok(UserLinking::UserLinked),
            None => return Ok(UserLinking::SubjectLinked),
        }
        sqlx::query!(
            "UPDATE users SET authentication_provider_id = $2, password_hash = NULL WHERE id = $1",
            user_id,
            authentication_provider,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(UserLinking::Linked)
    }

    /// Ends `user_id`'s sign-in through provider `provider_id`: removes
    /// their identity there and, when it is their provider (its id in any
    /// case, with or without dashes), gives them `default_provider` with
    /// `password_hash` as their local password, all or nothing. Whether
    /// anything changed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn unlink_user(&self, unlinking: &Unlinking<'_>) -> Result<bool, Error> {
        let mut transaction = self.pool.begin().await?;
        let removed = sqlx::query!(
            "DELETE FROM user_identities WHERE provider_id = $1 AND user_id = $2",
            unlinking.provider_id,
            unlinking.user_id,
        )
        .execute(&mut *transaction)
        .await?;
        let reset = sqlx::query!(
            "UPDATE users SET authentication_provider_id = $3, password_hash = $4
             WHERE id = $1
               AND replace(lower(authentication_provider_id), '-', '') = replace($2::text, '-', '')",
            unlinking.user_id,
            unlinking.provider_id.simple().to_string(),
            unlinking.default_provider,
            unlinking.password_hash,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(removed.rows_affected() + reset.rows_affected() > 0)
    }

    /// The users whose password provider `provider_id` keeps (its id in
    /// any case, with or without dashes), by name.
    ///
    /// # Errors
    /// The query fails.
    pub async fn password_users(&self, provider_id: Uuid) -> Result<Vec<ProviderUser>, Error> {
        let rows = sqlx::query!(
            "SELECT id, username, (password_hash IS NOT NULL AND password_hash <> '') AS \"has_local_password!\"
             FROM users
             WHERE replace(lower(authentication_provider_id), '-', '') = $1
             ORDER BY username",
            provider_id.simple().to_string(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ProviderUser {
                id: row.id,
                username: row.username,
                has_local_password: row.has_local_password,
            })
            .collect())
    }

    /// Gives `releases` (users of provider `provider_id`) `default_provider`
    /// and their new local passwords, all or nothing; a user who no longer
    /// signs in through that provider is left alone.
    ///
    /// # Errors
    /// The query fails.
    pub async fn release_users(
        &self,
        provider_id: Uuid,
        default_provider: &str,
        releases: &[Release<'_>],
    ) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await?;
        for release in releases {
            sqlx::query!(
                "UPDATE users SET authentication_provider_id = $3,
                        password_hash = COALESCE($4, password_hash)
                 WHERE id = $1
                   AND replace(lower(authentication_provider_id), '-', '') = $2",
                release.user_id,
                provider_id.simple().to_string(),
                default_provider,
                release.password_hash,
            )
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    /// Removes `user_id`'s own identity at provider `provider_id`, unless
    /// that provider keeps their password (`authentication_provider_id`
    /// naming it in any form a GUID is written): unlinking would leave
    /// them no way to sign in, which is an administrator's job
    /// (`unlink_user`).
    ///
    /// # Errors
    /// The query fails.
    pub async fn unlink_own(
        &self,
        provider_id: Uuid,
        user_id: Uuid,
    ) -> Result<OwnUnlinking, Error> {
        let mut transaction = self.pool.begin().await?;
        let password_provider: Option<String> = sqlx::query_scalar!(
            "SELECT authentication_provider_id FROM users WHERE id = $1 FOR UPDATE",
            user_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if password_provider.is_some_and(|id| Uuid::try_parse(&id) == Ok(provider_id)) {
            return Ok(OwnUnlinking::KeepsPassword);
        }
        let removed = sqlx::query!(
            "DELETE FROM user_identities WHERE provider_id = $1 AND user_id = $2",
            provider_id,
            user_id,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(if removed.rows_affected() > 0 {
            OwnUnlinking::Unlinked
        } else {
            OwnUnlinking::NotLinked
        })
    }

    /// `user_id`'s linked identities, by provider age.
    ///
    /// # Errors
    /// The query fails.
    pub async fn identities_of(&self, user_id: Uuid) -> Result<Vec<UserIdentity>, Error> {
        let identities = sqlx::query_as!(
            UserIdentity,
            "SELECT identity.provider_id, provider.name AS provider_name, identity.subject,
                    identity.user_id, identity.linked_at
             FROM user_identities identity
             JOIN sign_in_providers provider ON provider.id = identity.provider_id
             WHERE identity.user_id = $1
             ORDER BY provider.created_at, provider.id",
            user_id,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(identities)
    }
}
