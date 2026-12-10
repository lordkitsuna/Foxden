//! `PluginRepository`: the `plugins` table (ADR 0061), the plugins that
//! registered themselves, with their settings schema and configuration.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A registered plugin (its image left out).
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    pub id: Uuid,
    pub name: String,
    /// As .NET's `System.Version` writes it.
    pub version: String,
    pub description: String,
    pub overview: String,
    pub owner: String,
    pub category: String,
    pub changelog: String,
    /// The settings schema as the plugin sent it (checked then).
    pub settings_schema: Value,
    /// The values set, as stored.
    pub configuration: Value,
    pub has_image: bool,
    pub enabled: bool,
    pub registered_at: DateTime<Utc>,
    /// When it last registered or changed.
    pub updated_at: DateTime<Utc>,
}

/// What a plugin registers (its configuration and state are kept).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginRegistration {
    pub id: Uuid,
    pub name: String,
    pub version: String,
    pub description: String,
    pub overview: String,
    pub owner: String,
    pub category: String,
    pub changelog: String,
    pub settings_schema: Value,
}

/// A registration's outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Registered {
    pub plugin: Plugin,
    /// The version registered before, none for a new plugin.
    pub previous_version: Option<String>,
}

/// A plugin's image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginImage {
    pub bytes: Vec<u8>,
    /// Its MIME type.
    pub content_type: String,
}

/// Reads and writes plugins.
#[derive(Debug, Clone, Copy)]
pub struct PluginRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> PluginRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Every plugin, by name.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<Plugin>, Error> {
        let plugins = sqlx::query_as!(
            Plugin,
            r#"SELECT id, name, version, description, overview, owner, category, changelog,
                      settings_schema, configuration, image IS NOT NULL AS "has_image!",
                      enabled, registered_at, updated_at
               FROM plugins ORDER BY lower(name), id"#,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(plugins)
    }

    /// The plugin `id`, if registered.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, id: Uuid) -> Result<Option<Plugin>, Error> {
        let plugin = sqlx::query_as!(
            Plugin,
            r#"SELECT id, name, version, description, overview, owner, category, changelog,
                      settings_schema, configuration, image IS NOT NULL AS "has_image!",
                      enabled, registered_at, updated_at
               FROM plugins WHERE id = $1"#,
            id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(plugin)
    }

    /// Adds the plugin, or replaces what it registered before (keeping
    /// its configuration, image and state). Registrations of one plugin
    /// run one at a time, so each reports the version before it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn register(&self, registration: &PluginRegistration) -> Result<Registered, Error> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "SELECT pg_advisory_xact_lock(hashtextextended('plugin:' || $1::uuid::text, 0))",
            registration.id,
        )
        .execute(&mut *transaction)
        .await?;
        let previous_version =
            sqlx::query_scalar!("SELECT version FROM plugins WHERE id = $1", registration.id,)
                .fetch_optional(&mut *transaction)
                .await?;
        let plugin = sqlx::query_as!(
            Plugin,
            r#"INSERT INTO plugins (id, name, version, description, overview, owner, category,
                                    changelog, settings_schema)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
               ON CONFLICT (id) DO UPDATE SET
                   name = EXCLUDED.name, version = EXCLUDED.version,
                   description = EXCLUDED.description, overview = EXCLUDED.overview,
                   owner = EXCLUDED.owner, category = EXCLUDED.category,
                   changelog = EXCLUDED.changelog, settings_schema = EXCLUDED.settings_schema,
                   updated_at = now()
               RETURNING id, name, version, description, overview, owner, category, changelog,
                         settings_schema, configuration, image IS NOT NULL AS "has_image!",
                         enabled, registered_at, updated_at"#,
            registration.id,
            registration.name,
            registration.version,
            registration.description,
            registration.overview,
            registration.owner,
            registration.category,
            registration.changelog,
            registration.settings_schema,
        )
        .fetch_one(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Registered {
            plugin,
            previous_version,
        })
    }

    /// Enables or disables plugin `id` at `version`; whether that
    /// changed its state.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_enabled(&self, id: Uuid, version: &str, enabled: bool) -> Result<bool, Error> {
        let changed = sqlx::query!(
            "UPDATE plugins SET enabled = $3, updated_at = now()
             WHERE id = $1 AND version = $2 AND enabled <> $3",
            id,
            version,
            enabled,
        )
        .execute(self.pool)
        .await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Replaces plugin `id`'s configuration; whether that changed it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_configuration(&self, id: Uuid, configuration: &Value) -> Result<bool, Error> {
        let changed = sqlx::query!(
            "UPDATE plugins SET configuration = $2, updated_at = now()
             WHERE id = $1 AND configuration IS DISTINCT FROM $2",
            id,
            configuration,
        )
        .execute(self.pool)
        .await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Replaces plugin `id`'s image; whether it exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_image(&self, id: Uuid, image: &PluginImage) -> Result<bool, Error> {
        let changed = sqlx::query!(
            "UPDATE plugins SET image = $2, image_type = $3, updated_at = now() WHERE id = $1",
            id,
            image.bytes,
            image.content_type,
        )
        .execute(self.pool)
        .await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Plugin `id`'s image, if it is registered with one.
    ///
    /// # Errors
    /// The query fails.
    pub async fn image(&self, id: Uuid) -> Result<Option<PluginImage>, Error> {
        let image = sqlx::query_as!(
            PluginImage,
            r#"SELECT image AS "bytes!", image_type AS "content_type!"
               FROM plugins WHERE id = $1 AND image IS NOT NULL AND image_type IS NOT NULL"#,
            id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(image)
    }

    /// Forgets plugin `id` (at `version` when given); whether it was
    /// registered so.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: Uuid, version: Option<&str>) -> Result<bool, Error> {
        let removed = sqlx::query!(
            "DELETE FROM plugins WHERE id = $1 AND ($2::text IS NULL OR version = $2)",
            id,
            version,
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected() > 0)
    }
}
