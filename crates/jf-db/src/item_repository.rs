//! `ItemRepository`: load, save and delete items with their side-table data
//! and ancestor rows.

use jf_core::AudioData;
use jf_core::EpisodeData;
use jf_core::FileData;
use jf_core::Item;
use jf_core::ItemDates;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::ItemLinks;
use jf_core::ItemNames;
use jf_core::ItemRatings;
use jf_core::MetadataField;
use jf_core::MetadataSettings;
use jf_core::SeriesData;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::Transaction;
use uuid::Uuid;

use crate::Error;

/// Item storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct ItemRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> ItemRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The item with `id`, with its side-table data, or `None`.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    #[expect(
        clippy::too_many_lines,
        reason = "maps a 48-column row field by field; splitting it hides the mapping"
    )]
    pub async fn get(&self, id: ItemId) -> Result<Option<Item>, Error> {
        let row = sqlx::query_file!("queries/item_get.sql", id.as_uuid())
            .fetch_optional(self.pool)
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut locked_fields = Vec::with_capacity(row.locked_fields.len());
        for field in &row.locked_fields {
            locked_fields.push(field.parse::<MetadataField>()?);
        }
        Ok(Some(Item {
            id: ItemId::from_uuid(row.id),
            kind: row.kind.parse::<ItemKind>()?,
            links: ItemLinks {
                parent_id: row.parent_id.map(ItemId::from_uuid),
                top_parent_id: row.top_parent_id.map(ItemId::from_uuid),
                owner_id: row.owner_id.map(ItemId::from_uuid),
                series_id: row.series_id.map(ItemId::from_uuid),
                season_id: row.season_id.map(ItemId::from_uuid),
            },
            names: ItemNames {
                name: row.name,
                original_title: row.original_title,
                sort_name: row.sort_name,
                forced_sort_name: row.forced_sort_name,
                series_name: row.series_name,
                season_name: row.season_name,
            },
            is_folder: row.is_folder,
            is_virtual: row.is_virtual,
            is_locked: row.is_locked,
            media_type: row.media_type.as_deref().map(str::parse).transpose()?,
            extra_type: row.extra_type.as_deref().map(str::parse).transpose()?,
            path: row.path,
            presentation_unique_key: row.presentation_unique_key,
            series_presentation_unique_key: row.series_presentation_unique_key,
            user_data_key: row.user_data_key,
            overview: row.overview,
            tagline: row.tagline,
            ratings: ItemRatings {
                official_rating: row.official_rating,
                custom_rating: row.custom_rating,
                community_rating: row.community_rating,
                critic_rating: row.critic_rating,
                inherited_parental_rating_value: row.inherited_parental_rating_value,
                inherited_parental_rating_sub_value: row.inherited_parental_rating_sub_value,
                unrated_type: row.unrated_type,
            },
            index_number: row.index_number,
            parent_index_number: row.parent_index_number,
            run_time_ticks: row.run_time_ticks,
            dates: ItemDates {
                premiere_date: row.premiere_date,
                production_year: row.production_year,
                start_date: row.start_date,
                end_date: row.end_date,
                date_created: row.date_created,
                date_modified: row.date_modified,
                date_last_refreshed: row.date_last_refreshed,
                date_last_saved: row.date_last_saved,
                date_last_media_added: row.date_last_media_added,
            },
            production_locations: row.production_locations,
            metadata: MetadataSettings {
                preferred_language: row.preferred_metadata_language,
                preferred_country_code: row.preferred_metadata_country_code,
                locked_fields,
            },
            data: row.data,
            episode: row.has_episode.then_some(EpisodeData {
                index_number_end: row.index_number_end,
                airs_before_season: row.airs_before_season,
                airs_after_season: row.airs_after_season,
                airs_before_episode: row.airs_before_episode,
            }),
            series: if row.has_series {
                Some(SeriesData {
                    status: row.series_status.as_deref().map(str::parse).transpose()?,
                    air_days: row.air_days.unwrap_or_default(),
                    air_time: row.air_time,
                    display_order: row.display_order,
                })
            } else {
                None
            },
            audio: row.has_audio.then_some(AudioData {
                album: row.album,
                lufs: row.lufs,
                normalization_gain: row.normalization_gain,
            }),
            file: row.has_file.then_some(FileData {
                size: row.size,
                file_modified: row.file_modified,
                container: row.container,
                width: row.width,
                height: row.height,
                total_bitrate: row.total_bitrate,
            }),
        }))
    }

    /// Inserts or replaces `item` and its side-table rows (a side table
    /// whose data is `None` loses the item's row), in one transaction.
    ///
    /// # Errors
    /// A query fails (e.g. a link points at a missing item).
    pub async fn save(&self, item: &Item) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await?;
        upsert_item(&mut transaction, item).await?;
        let id = item.id.as_uuid();
        save_episode(&mut transaction, id, item.episode.as_ref()).await?;
        save_series(&mut transaction, id, item.series.as_ref()).await?;
        save_audio(&mut transaction, id, item.audio.as_ref()).await?;
        save_file(&mut transaction, id, item.file.as_ref()).await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Deletes the item (and, by cascade, its children, side rows and
    /// links). Returns whether it existed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: ItemId) -> Result<bool, Error> {
        let result = sqlx::query!("DELETE FROM items WHERE id = $1", id.as_uuid())
            .execute(self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Replaces the item's ancestors; `ancestors[0]` is the direct parent,
    /// then upwards.
    ///
    /// # Errors
    /// A query fails (e.g. an ancestor does not exist).
    pub async fn set_ancestors(&self, id: ItemId, ancestors: &[ItemId]) -> Result<(), Error> {
        let ancestor_ids: Vec<Uuid> = ancestors
            .iter()
            .map(|ancestor| ancestor.as_uuid())
            .collect();
        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            "DELETE FROM item_ancestors WHERE item_id = $1",
            id.as_uuid()
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO item_ancestors (item_id, ancestor_id, depth)
             SELECT $1, ancestor, depth::integer
             FROM unnest($2::uuid[]) WITH ORDINALITY AS a (ancestor, depth)",
            id.as_uuid(),
            &ancestor_ids,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// The item's ancestors, direct parent first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn ancestors(&self, id: ItemId) -> Result<Vec<ItemId>, Error> {
        let rows = sqlx::query!(
            "SELECT ancestor_id FROM item_ancestors WHERE item_id = $1 ORDER BY depth",
            id.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ItemId::from_uuid(row.ancestor_id))
            .collect())
    }
}

/// Inserts or updates the `items` row.
#[expect(
    clippy::too_many_lines,
    reason = "binds the 48 columns of an items row, one per line"
)]
async fn upsert_item(
    transaction: &mut Transaction<'_, Postgres>,
    item: &Item,
) -> Result<(), Error> {
    let links = &item.links;
    let names = &item.names;
    let ratings = &item.ratings;
    let dates = &item.dates;
    let locked_fields: Vec<&str> = item
        .metadata
        .locked_fields
        .iter()
        .map(|field| field.as_str())
        .collect();
    sqlx::query_file!(
        "queries/item_upsert.sql",
        item.id.as_uuid(),
        item.kind.as_str(),
        links.parent_id.map(ItemId::as_uuid),
        links.top_parent_id.map(ItemId::as_uuid),
        links.owner_id.map(ItemId::as_uuid),
        item.extra_type.map(|extra_type| extra_type.as_str()),
        links.series_id.map(ItemId::as_uuid),
        links.season_id.map(ItemId::as_uuid),
        names.series_name.as_deref(),
        names.season_name.as_deref(),
        item.is_folder,
        item.is_virtual,
        item.is_locked,
        item.media_type.map(|media_type| media_type.as_str()),
        names.name,
        names.original_title.as_deref(),
        names.sort_name,
        names.forced_sort_name.as_deref(),
        item.path.as_deref(),
        item.presentation_unique_key.as_deref(),
        item.series_presentation_unique_key.as_deref(),
        item.user_data_key,
        item.overview.as_deref(),
        item.tagline.as_deref(),
        ratings.official_rating.as_deref(),
        ratings.custom_rating.as_deref(),
        ratings.community_rating,
        ratings.critic_rating,
        ratings.inherited_parental_rating_value,
        ratings.inherited_parental_rating_sub_value,
        ratings.unrated_type.as_deref(),
        dates.premiere_date,
        dates.production_year,
        dates.start_date,
        dates.end_date,
        item.index_number,
        item.parent_index_number,
        item.run_time_ticks,
        item.metadata.preferred_language.as_deref(),
        item.metadata.preferred_country_code.as_deref(),
        &item.production_locations,
        &locked_fields as &[&str],
        dates.date_created,
        dates.date_modified,
        dates.date_last_refreshed,
        dates.date_last_saved,
        dates.date_last_media_added,
        item.data,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

async fn save_episode(
    transaction: &mut Transaction<'_, Postgres>,
    id: Uuid,
    episode: Option<&EpisodeData>,
) -> Result<(), Error> {
    let Some(episode) = episode else {
        sqlx::query!("DELETE FROM episodes WHERE item_id = $1", id)
            .execute(&mut **transaction)
            .await?;
        return Ok(());
    };
    sqlx::query!(
        "INSERT INTO episodes (item_id, index_number_end, airs_before_season, airs_after_season, airs_before_episode)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (item_id) DO UPDATE SET
             index_number_end = EXCLUDED.index_number_end,
             airs_before_season = EXCLUDED.airs_before_season,
             airs_after_season = EXCLUDED.airs_after_season,
             airs_before_episode = EXCLUDED.airs_before_episode",
        id,
        episode.index_number_end,
        episode.airs_before_season,
        episode.airs_after_season,
        episode.airs_before_episode,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

async fn save_series(
    transaction: &mut Transaction<'_, Postgres>,
    id: Uuid,
    series: Option<&SeriesData>,
) -> Result<(), Error> {
    let Some(series) = series else {
        sqlx::query!("DELETE FROM series WHERE item_id = $1", id)
            .execute(&mut **transaction)
            .await?;
        return Ok(());
    };
    sqlx::query!(
        "INSERT INTO series (item_id, status, air_days, air_time, display_order)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (item_id) DO UPDATE SET
             status = EXCLUDED.status, air_days = EXCLUDED.air_days,
             air_time = EXCLUDED.air_time, display_order = EXCLUDED.display_order",
        id,
        series.status.map(|status| status.as_str()),
        &series.air_days,
        series.air_time.as_deref(),
        series.display_order.as_deref(),
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

async fn save_audio(
    transaction: &mut Transaction<'_, Postgres>,
    id: Uuid,
    audio: Option<&AudioData>,
) -> Result<(), Error> {
    let Some(audio) = audio else {
        sqlx::query!("DELETE FROM audio_items WHERE item_id = $1", id)
            .execute(&mut **transaction)
            .await?;
        return Ok(());
    };
    sqlx::query!(
        "INSERT INTO audio_items (item_id, album, lufs, normalization_gain)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (item_id) DO UPDATE SET
             album = EXCLUDED.album, lufs = EXCLUDED.lufs,
             normalization_gain = EXCLUDED.normalization_gain",
        id,
        audio.album.as_deref(),
        audio.lufs,
        audio.normalization_gain,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

async fn save_file(
    transaction: &mut Transaction<'_, Postgres>,
    id: Uuid,
    file: Option<&FileData>,
) -> Result<(), Error> {
    let Some(file) = file else {
        sqlx::query!("DELETE FROM item_files WHERE item_id = $1", id)
            .execute(&mut **transaction)
            .await?;
        return Ok(());
    };
    sqlx::query!(
        "INSERT INTO item_files (item_id, size, file_modified, container, width, height, total_bitrate)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (item_id) DO UPDATE SET
             size = EXCLUDED.size, file_modified = EXCLUDED.file_modified,
             container = EXCLUDED.container, width = EXCLUDED.width,
             height = EXCLUDED.height, total_bitrate = EXCLUDED.total_bitrate",
        id,
        file.size,
        file.file_modified,
        file.container.as_deref(),
        file.width,
        file.height,
        file.total_bitrate,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}
