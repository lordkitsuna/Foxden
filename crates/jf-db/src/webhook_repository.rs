//! `WebhookRepository`: the `webhooks` table (ADR 0061), the outgoing
//! webhooks server events are posted to.

use std::fmt;

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A webhook (its secret left out of `Debug`).
#[derive(Clone, PartialEq, Eq)]
pub struct Webhook {
    pub id: Uuid,
    /// What the administrator calls it.
    pub name: String,
    /// Where deliveries are posted (`http` or `https`).
    pub url: String,
    /// The HMAC-SHA256 key deliveries are signed with.
    pub secret: String,
    /// The event types delivered; empty for all.
    pub event_types: Vec<String>,
    /// Whether events are delivered.
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

impl fmt::Debug for Webhook {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Webhook")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("event_types", &self.event_types)
            .field("enabled", &self.enabled)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// A webhook's settings, to create or replace one (as [`Webhook`]'s
/// fields; the secret left out of `Debug`).
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookSettings {
    pub name: String,
    pub url: String,
    pub secret: String,
    pub event_types: Vec<String>,
    pub enabled: bool,
}

impl fmt::Debug for WebhookSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebhookSettings")
            .field("name", &self.name)
            .field("event_types", &self.event_types)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// Reads and writes webhooks.
#[derive(Debug, Clone, Copy)]
pub struct WebhookRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> WebhookRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Every webhook, oldest first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<Webhook>, Error> {
        let webhooks = sqlx::query_as!(
            Webhook,
            "SELECT id, name, url, secret, event_types, enabled, created_at
             FROM webhooks ORDER BY created_at, id",
        )
        .fetch_all(self.pool)
        .await?;
        Ok(webhooks)
    }

    /// The webhook `id`, if any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, id: Uuid) -> Result<Option<Webhook>, Error> {
        let webhook = sqlx::query_as!(
            Webhook,
            "SELECT id, name, url, secret, event_types, enabled, created_at
             FROM webhooks WHERE id = $1",
            id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(webhook)
    }

    /// Adds a webhook with a new id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn create(&self, settings: &WebhookSettings) -> Result<Webhook, Error> {
        let webhook = sqlx::query_as!(
            Webhook,
            "INSERT INTO webhooks (id, name, url, secret, event_types, enabled)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, name, url, secret, event_types, enabled, created_at",
            Uuid::new_v4(),
            settings.name,
            settings.url,
            settings.secret,
            &settings.event_types,
            settings.enabled,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(webhook)
    }

    /// Replaces the settings of webhook `id`; the webhook, if it exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update(
        &self,
        id: Uuid,
        settings: &WebhookSettings,
    ) -> Result<Option<Webhook>, Error> {
        let webhook = sqlx::query_as!(
            Webhook,
            "UPDATE webhooks SET name = $2, url = $3, secret = $4, event_types = $5, enabled = $6
             WHERE id = $1
             RETURNING id, name, url, secret, event_types, enabled, created_at",
            id,
            settings.name,
            settings.url,
            settings.secret,
            &settings.event_types,
            settings.enabled,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(webhook)
    }

    /// Removes webhook `id`; whether it existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: Uuid) -> Result<bool, Error> {
        let removed = sqlx::query!("DELETE FROM webhooks WHERE id = $1", id)
            .execute(self.pool)
            .await?;
        Ok(removed.rows_affected() > 0)
    }
}
