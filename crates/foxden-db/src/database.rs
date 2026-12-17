//! `Database`: the connection pool, with the schema migrated.

use std::time::Duration;

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

use crate::ActivityLogRepository;
use crate::ApiKeyRepository;
use crate::DeviceOverrideRepository;
use crate::DeviceRepository;
use crate::DisplayPreferencesRepository;
use crate::EqualizerProfileRepository;
use crate::Error;
use crate::HiddenResumeRepository;
use crate::ItemRepository;
use crate::LearnedLimitRepository;
use crate::LibraryRepository;
use crate::LibraryTrackDefaultsRepository;
use crate::LinkedChildRepository;
use crate::LoudnessRepository;
use crate::LyricsMissRepository;
use crate::MediaSegmentRepository;
use crate::PlaybackDecisionRepository;
use crate::PlaylistAccessRepository;
use crate::PluginRepository;
use crate::RustpipedAccountRepository;
use crate::SignInProviderRepository;
use crate::StereoDownmixRepository;
use crate::TableExport;
use crate::TableImport;
use crate::TrickplayRepository;
use crate::UserDataRepository;
use crate::UserRepository;
use crate::WebhookRepository;

/// The embedded schema migrations (`crates/foxden-db/migrations`).
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Connection pool limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolOptions {
    pub max_connections: u32,
    pub acquire_timeout: Duration,
}

/// A migrated Postgres connection pool.
#[derive(Debug, Clone)]
pub struct Database {
    pool: PgPool,
}

impl Database {
    /// Connects to `database_url` and applies pending migrations. Requests
    /// wait at most `options.acquire_timeout` for a free connection.
    ///
    /// # Errors
    /// The connection or a migration fails.
    pub async fn connect(database_url: &str, options: PoolOptions) -> Result<Self, Error> {
        let pool = PgPoolOptions::new()
            .max_connections(options.max_connections)
            .acquire_timeout(options.acquire_timeout)
            .connect(database_url)
            .await?;
        Self::from_pool(pool).await
    }

    /// Wraps an existing pool and applies pending migrations.
    ///
    /// # Errors
    /// A migration fails.
    pub async fn from_pool(pool: PgPool) -> Result<Self, Error> {
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// A second pool to the same database with the same limits, opening
    /// connections only when first used. Background work (scans, tasks)
    /// runs on a runtime of its own at low priority (`foxden-os`), and a
    /// connection is driven by the runtime that opened it: sharing one
    /// pool would let a busy background runtime hold up requests'
    /// queries on connections it opened.
    #[must_use]
    pub fn another_pool(&self) -> Self {
        let pool = self
            .pool
            .options()
            .clone()
            .connect_lazy_with((*self.pool.connect_options()).clone());
        Self { pool }
    }

    /// The pool, for repositories.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Whether the database answers (Jellyfin's health check,
    /// `CanConnectAsync`): a connection from the pool, which sqlx pings
    /// when it reuses one, within the acquire timeout. A pool whose
    /// connections all stay busy past that timeout counts as answering:
    /// the database is working, and restarting the server would not help.
    ///
    /// # Errors
    /// No connection can be had: the database is down or refuses, or the
    /// pool is closed.
    pub async fn check_connection(&self) -> Result<(), Error> {
        match self.pool.acquire().await {
            Ok(_) | Err(sqlx::Error::PoolTimedOut) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// A consistent read of every table, for a backup.
    ///
    /// # Errors
    /// The transaction cannot start.
    pub async fn begin_export(&self) -> Result<TableExport, Error> {
        TableExport::begin(&self.pool).await
    }

    /// Empties every table for a restore; see `TableImport`.
    ///
    /// # Errors
    /// A statement fails.
    pub async fn begin_import(&self) -> Result<TableImport, Error> {
        TableImport::begin(&self.pool).await
    }

    /// The applied migration versions, in order.
    ///
    /// # Errors
    /// The query fails.
    pub async fn applied_migrations(&self) -> Result<Vec<i64>, Error> {
        let versions = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&self.pool)
            .await?;
        Ok(versions)
    }

    /// Closes the pool, waiting for checked-out connections to return.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Item storage.
    #[must_use]
    pub const fn items(&self) -> ItemRepository<'_> {
        ItemRepository::new(&self.pool)
    }

    /// Device sessions.
    #[must_use]
    pub const fn devices(&self) -> DeviceRepository<'_> {
        DeviceRepository::new(&self.pool)
    }

    /// Users.
    #[must_use]
    pub const fn users(&self) -> UserRepository<'_> {
        UserRepository::new(&self.pool)
    }

    /// Libraries (virtual folders).
    #[must_use]
    pub const fn libraries(&self) -> LibraryRepository<'_> {
        LibraryRepository::new(&self.pool)
    }

    /// How clients show views to users.
    #[must_use]
    pub const fn display_preferences(&self) -> DisplayPreferencesRepository<'_> {
        DisplayPreferencesRepository::new(&self.pool)
    }

    /// The ordered children of playlists and collections.
    #[must_use]
    pub const fn linked_children(&self) -> LinkedChildRepository<'_> {
        LinkedChildRepository::new(&self.pool)
    }

    /// Playlist owners and shares.
    #[must_use]
    pub const fn playlist_access(&self) -> PlaylistAccessRepository<'_> {
        PlaylistAccessRepository::new(&self.pool)
    }

    /// Users' play state, favourites and ratings.
    #[must_use]
    pub const fn user_data(&self) -> UserDataRepository<'_> {
        UserDataRepository::new(&self.pool)
    }

    /// API keys.
    #[must_use]
    pub const fn api_keys(&self) -> ApiKeyRepository<'_> {
        ApiKeyRepository::new(&self.pool)
    }

    /// Administrators' settings for devices over their profiles (ADR
    /// 0019).
    #[must_use]
    pub const fn device_overrides(&self) -> DeviceOverrideRepository<'_> {
        DeviceOverrideRepository::new(&self.pool)
    }

    /// The registered plugins.
    #[must_use]
    pub const fn plugins(&self) -> PluginRepository<'_> {
        PluginRepository::new(&self.pool)
    }

    /// Users' links to rustpiped.
    #[must_use]
    pub const fn rustpiped_accounts(&self) -> RustpipedAccountRepository<'_> {
        RustpipedAccountRepository::new(&self.pool)
    }

    /// The external sign-in providers and linked identities.
    #[must_use]
    pub const fn sign_in_providers(&self) -> SignInProviderRepository<'_> {
        SignInProviderRepository::new(&self.pool)
    }

    /// The outgoing webhooks.
    #[must_use]
    pub const fn webhooks(&self) -> WebhookRepository<'_> {
        WebhookRepository::new(&self.pool)
    }

    /// Measured loudness (`AudioNormalizationTask`).
    #[must_use]
    pub const fn loudness(&self) -> LoudnessRepository<'_> {
        LoudnessRepository::new(&self.pool)
    }

    /// The activity log.
    #[must_use]
    pub const fn activity_log(&self) -> ActivityLogRepository<'_> {
        ActivityLogRepository::new(&self.pool)
    }

    /// Skippable segments and the episodes compared for them (ADR 0031).
    #[must_use]
    pub const fn media_segments(&self) -> MediaSegmentRepository<'_> {
        MediaSegmentRepository::new(&self.pool)
    }

    /// Trickplay sets.
    #[must_use]
    pub const fn trickplay(&self) -> TrickplayRepository<'_> {
        TrickplayRepository::new(&self.pool)
    }

    /// Users' parametric equalizer profiles (P23.8p).
    #[must_use]
    pub const fn equalizer_profiles(&self) -> EqualizerProfileRepository<'_> {
        EqualizerProfileRepository::new(&self.pool)
    }

    /// Users' audio and subtitle defaults per library (P23.8n).
    #[must_use]
    pub const fn library_track_defaults(&self) -> LibraryTrackDefaultsRepository<'_> {
        LibraryTrackDefaultsRepository::new(&self.pool)
    }

    /// What users hid from Continue Watching and Next Up (ADR 0026).
    #[must_use]
    pub const fn hidden_resume_items(&self) -> HiddenResumeRepository<'_> {
        HiddenResumeRepository::new(&self.pool)
    }

    /// The bolder decisions devices failed with (ADR 0019).
    #[must_use]
    pub const fn learned_limits(&self) -> LearnedLimitRepository<'_> {
        LearnedLimitRepository::new(&self.pool)
    }

    /// What playback decisions came to (ADR 0019).
    #[must_use]
    pub const fn playback_decisions(&self) -> PlaybackDecisionRepository<'_> {
        PlaybackDecisionRepository::new(&self.pool)
    }

    /// Tracks still without lyrics, and lyrics lookups that missed.
    #[must_use]
    pub const fn lyrics_misses(&self) -> LyricsMissRepository<'_> {
        LyricsMissRepository::new(&self.pool)
    }

    /// Where users want audio mixed to stereo on the server (ADR 0011).
    #[must_use]
    pub const fn stereo_downmix(&self) -> StereoDownmixRepository<'_> {
        StereoDownmixRepository::new(&self.pool)
    }
}
