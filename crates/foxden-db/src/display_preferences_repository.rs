//! `DisplayPreferencesRepository`: the `display_preferences` table.

use std::str::FromStr;

use foxden_core::CustomPreference;
use foxden_core::DisplayPreferences;
use foxden_core::HomeSection;
use foxden_core::HomeSectionType;
use foxden_core::IndexingKind;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// Whose preferences, for which view, in which client.
#[derive(Debug, Clone, Copy)]
pub struct DisplayPreferencesKey<'a> {
    pub user_id: Uuid,
    pub item_id: Uuid,
    pub client: &'a str,
}

/// A `display_preferences` row as read.
#[expect(clippy::struct_excessive_bools, reason = "one per boolean column")]
struct DisplayPreferencesRow {
    show_sidebar: bool,
    show_backdrop: bool,
    scroll_direction: String,
    index_by: Option<String>,
    skip_forward_length: i32,
    skip_backward_length: i32,
    chromecast_version: String,
    enable_next_video_info_overlay: bool,
    dashboard_theme: Option<String>,
    tv_home: Option<String>,
    home_section_orders: Vec<i32>,
    home_section_kinds: Vec<String>,
    sort_by: String,
    sort_order: String,
    remember_indexing: bool,
    remember_sorting: bool,
    custom_keys: Vec<String>,
    custom_values: Vec<Option<String>>,
}

impl DisplayPreferencesRow {
    /// The preferences; names the server did not write read as defaults.
    fn into_preferences(self) -> DisplayPreferences {
        let defaults = DisplayPreferences::default();
        let home_sections = self
            .home_section_orders
            .into_iter()
            .zip(self.home_section_kinds)
            .map(|(order, kind)| HomeSection {
                order,
                kind: parsed(&kind, HomeSectionType::None),
            })
            .collect();
        let custom = self
            .custom_keys
            .into_iter()
            .zip(self.custom_values)
            .map(|(key, value)| CustomPreference { key, value })
            .collect();
        DisplayPreferences {
            show_sidebar: self.show_sidebar,
            show_backdrop: self.show_backdrop,
            scroll_direction: parsed(&self.scroll_direction, defaults.scroll_direction),
            index_by: self
                .index_by
                .and_then(|name| IndexingKind::from_str(&name).ok()),
            skip_forward_length: self.skip_forward_length,
            skip_backward_length: self.skip_backward_length,
            chromecast_version: parsed(&self.chromecast_version, defaults.chromecast_version),
            enable_next_video_info_overlay: self.enable_next_video_info_overlay,
            dashboard_theme: self.dashboard_theme,
            tv_home: self.tv_home,
            home_sections,
            sort_by: self.sort_by,
            sort_order: parsed(&self.sort_order, defaults.sort_order),
            remember_indexing: self.remember_indexing,
            remember_sorting: self.remember_sorting,
            custom,
        }
    }
}

/// `name` as a `T`, or `default` for a name the server never writes.
fn parsed<T: FromStr>(name: &str, default: T) -> T {
    name.parse().unwrap_or(default)
}

/// Display preference storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct DisplayPreferencesRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> DisplayPreferencesRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The stored preferences, or `None` when none were saved.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(
        &self,
        key: DisplayPreferencesKey<'_>,
    ) -> Result<Option<DisplayPreferences>, Error> {
        let row = sqlx::query_as!(
            DisplayPreferencesRow,
            r#"SELECT show_sidebar, show_backdrop, scroll_direction, index_by,
                    skip_forward_length, skip_backward_length, chromecast_version,
                    enable_next_video_info_overlay, dashboard_theme, tv_home,
                    home_section_orders, home_section_kinds, sort_by, sort_order,
                    remember_indexing, remember_sorting, custom_keys,
                    custom_values AS "custom_values: Vec<Option<String>>"
             FROM display_preferences
             WHERE user_id = $1 AND item_id = $2 AND client = $3"#,
            key.user_id,
            key.item_id,
            key.client,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(DisplayPreferencesRow::into_preferences))
    }

    /// Stores `preferences`, replacing what was there.
    ///
    /// # Errors
    /// The query fails (e.g. the user does not exist).
    pub async fn save(
        &self,
        key: DisplayPreferencesKey<'_>,
        preferences: &DisplayPreferences,
    ) -> Result<(), Error> {
        let orders: Vec<i32> = preferences
            .home_sections
            .iter()
            .map(|section| section.order)
            .collect();
        let kinds: Vec<&str> = preferences
            .home_sections
            .iter()
            .map(|section| section.kind.as_str())
            .collect();
        let custom_keys: Vec<&str> = preferences
            .custom
            .iter()
            .map(|custom| custom.key.as_str())
            .collect();
        let custom_values: Vec<Option<&str>> = preferences
            .custom
            .iter()
            .map(|custom| custom.value.as_deref())
            .collect();
        sqlx::query_file!(
            "queries/display_preferences_save.sql",
            key.user_id,
            key.item_id,
            key.client,
            preferences.show_sidebar,
            preferences.show_backdrop,
            preferences.scroll_direction.as_str(),
            preferences.index_by.map(IndexingKind::as_str),
            preferences.skip_forward_length,
            preferences.skip_backward_length,
            preferences.chromecast_version.as_str(),
            preferences.enable_next_video_info_overlay,
            preferences.dashboard_theme,
            preferences.tv_home,
            &orders,
            &kinds as &[&str],
            preferences.sort_by,
            preferences.sort_order.as_str(),
            preferences.remember_indexing,
            preferences.remember_sorting,
            &custom_keys as &[&str],
            &custom_values as &[Option<&str>],
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
