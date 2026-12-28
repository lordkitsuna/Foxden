//! Batch saves of the per-kind side tables (`episodes`, `series`,
//! `box_sets`, `audio_items`, `item_files`): one statement per table for the items
//! that have the data and one for those that lost it. Rows equal to the
//! stored ones are not rewritten.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use serde_json::Value;
use sqlx::Postgres;
use sqlx::Transaction;
use uuid::Uuid;

use crate::Error;

/// Saves the side-table rows of every item in the batch; an item whose
/// data is `None` loses its row. Returns how many rows were written.
pub(crate) async fn save_side_rows(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut written = save_episodes(transaction, items).await?;
    written += save_series(transaction, items).await?;
    written += save_box_sets(transaction, items).await?;
    written += save_audio(transaction, items).await?;
    written += save_files(transaction, items).await?;
    Ok(written)
}

async fn save_episodes(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut without = Vec::new();
    let mut ids = Vec::new();
    let mut index_end = Vec::new();
    let mut before_season = Vec::new();
    let mut after_season = Vec::new();
    let mut before_episode = Vec::new();
    for item in items {
        let Some(episode) = &item.episode else {
            without.push(item.id.as_uuid());
            continue;
        };
        ids.push(item.id.as_uuid());
        index_end.push(episode.index_number_end);
        before_season.push(episode.airs_before_season);
        after_season.push(episode.airs_after_season);
        before_episode.push(episode.airs_before_episode);
    }
    let deleted = sqlx::query!("DELETE FROM episodes WHERE item_id = ANY($1)", &without)
        .execute(&mut **transaction)
        .await?;
    let saved = sqlx::query!(
        "INSERT INTO episodes (item_id, index_number_end, airs_before_season,
             airs_after_season, airs_before_episode)
         SELECT * FROM unnest($1::uuid[], $2::int4[], $3::int4[], $4::int4[], $5::int4[])
         ON CONFLICT (item_id) DO UPDATE SET
             index_number_end = EXCLUDED.index_number_end,
             airs_before_season = EXCLUDED.airs_before_season,
             airs_after_season = EXCLUDED.airs_after_season,
             airs_before_episode = EXCLUDED.airs_before_episode
         WHERE ROW(episodes.*) IS DISTINCT FROM ROW(EXCLUDED.*)",
        &ids,
        &index_end as &[Option<i32>],
        &before_season as &[Option<i32>],
        &after_season as &[Option<i32>],
        &before_episode as &[Option<i32>],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(deleted.rows_affected() + saved.rows_affected())
}

async fn save_series(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut without = Vec::new();
    let mut ids = Vec::new();
    let mut status = Vec::new();
    let mut air_days = Vec::new();
    let mut air_time = Vec::new();
    let mut display_order = Vec::new();
    for item in items {
        let Some(series) = &item.series else {
            without.push(item.id.as_uuid());
            continue;
        };
        ids.push(item.id.as_uuid());
        status.push(series.status.map(|status| status.as_str()));
        air_days.push(Value::from(series.air_days.clone()));
        air_time.push(series.air_time.as_deref());
        display_order.push(series.display_order.as_deref());
    }
    let deleted = sqlx::query!("DELETE FROM series WHERE item_id = ANY($1)", &without)
        .execute(&mut **transaction)
        .await?;
    let saved = sqlx::query!(
        "INSERT INTO series (item_id, status, air_days, air_time, display_order)
         SELECT batch.item_id, batch.status,
             ARRAY(SELECT jsonb_array_elements_text(batch.air_days)),
             batch.air_time, batch.display_order
         FROM unnest($1::uuid[], $2::text[], $3::jsonb[], $4::text[], $5::text[])
             AS batch (item_id, status, air_days, air_time, display_order)
         ON CONFLICT (item_id) DO UPDATE SET
             status = EXCLUDED.status, air_days = EXCLUDED.air_days,
             air_time = EXCLUDED.air_time, display_order = EXCLUDED.display_order
         WHERE ROW(series.*) IS DISTINCT FROM ROW(EXCLUDED.*)",
        &ids,
        &status as &[Option<&str>],
        &air_days,
        &air_time as &[Option<&str>],
        &display_order as &[Option<&str>],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(deleted.rows_affected() + saved.rows_affected())
}

async fn save_box_sets(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut without = Vec::new();
    let mut ids = Vec::new();
    let mut display_order = Vec::new();
    for item in items {
        let Some(box_set) = &item.box_set else {
            without.push(item.id.as_uuid());
            continue;
        };
        ids.push(item.id.as_uuid());
        display_order.push(box_set.display_order.as_deref());
    }
    let deleted = sqlx::query!("DELETE FROM box_sets WHERE item_id = ANY($1)", &without)
        .execute(&mut **transaction)
        .await?;
    let saved = sqlx::query!(
        "INSERT INTO box_sets (item_id, display_order)
         SELECT * FROM unnest($1::uuid[], $2::text[])
         ON CONFLICT (item_id) DO UPDATE SET display_order = EXCLUDED.display_order
         WHERE ROW(box_sets.*) IS DISTINCT FROM ROW(EXCLUDED.*)",
        &ids,
        &display_order as &[Option<&str>],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(deleted.rows_affected() + saved.rows_affected())
}

async fn save_audio(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut without = Vec::new();
    let mut ids = Vec::new();
    let mut album = Vec::new();
    let mut gain = Vec::new();
    for item in items {
        let Some(audio) = &item.audio else {
            without.push(item.id.as_uuid());
            continue;
        };
        ids.push(item.id.as_uuid());
        album.push(audio.album.as_deref());
        gain.push(audio.normalization_gain);
    }
    let deleted = sqlx::query!("DELETE FROM audio_items WHERE item_id = ANY($1)", &without)
        .execute(&mut **transaction)
        .await?;
    let saved = sqlx::query!(
        "INSERT INTO audio_items (item_id, album, normalization_gain)
         SELECT * FROM unnest($1::uuid[], $2::text[], $3::real[])
         ON CONFLICT (item_id) DO UPDATE SET
             album = EXCLUDED.album,
             normalization_gain = EXCLUDED.normalization_gain
         WHERE ROW(audio_items.*) IS DISTINCT FROM ROW(EXCLUDED.*)",
        &ids,
        &album as &[Option<&str>],
        &gain as &[Option<f32>],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(deleted.rows_affected() + saved.rows_affected())
}

/// The `item_files` columns of a batch, one entry per item with a file.
#[derive(Default)]
struct FileColumns<'a> {
    /// Items without a file (their rows go).
    without: Vec<Uuid>,
    ids: Vec<Uuid>,
    size: Vec<Option<i64>>,
    modified: Vec<Option<DateTime<Utc>>>,
    container: Vec<Option<&'a str>>,
    width: Vec<Option<i32>>,
    height: Vec<Option<i32>>,
    bitrate: Vec<Option<i32>>,
    peak: Vec<Option<i32>>,
    subtitles: Vec<bool>,
    timestamps: Vec<Option<&'a str>>,
    /// One JSON array per row: arrays of arrays must be rectangular.
    sidecars: Vec<String>,
    hidden: Vec<String>,
}

impl<'a> FileColumns<'a> {
    fn of(items: &'a [Item]) -> Self {
        let mut columns = Self::default();
        for item in items {
            let Some(file) = &item.file else {
                columns.without.push(item.id.as_uuid());
                continue;
            };
            columns.ids.push(item.id.as_uuid());
            columns.size.push(file.size);
            columns.modified.push(file.file_modified);
            columns.container.push(file.container.as_deref());
            columns.width.push(file.width);
            columns.height.push(file.height);
            columns.bitrate.push(file.total_bitrate);
            columns.peak.push(file.peak_bitrate);
            columns.subtitles.push(file.has_subtitles);
            columns
                .timestamps
                .push(file.timestamp.map(|timestamp| timestamp.as_str()));
            columns.sidecars.push(json_list(&file.sidecar_files));
            columns.hidden.push(json_list(&file.hidden_sidecars));
        }
        columns
    }
}

/// `list` as a JSON array of strings.
fn json_list(list: &[String]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_owned())
}

async fn save_files(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let FileColumns {
        without,
        ids,
        size,
        modified,
        container,
        width,
        height,
        bitrate,
        peak,
        subtitles,
        timestamps,
        sidecars,
        hidden,
    } = FileColumns::of(items);
    let deleted = sqlx::query!("DELETE FROM item_files WHERE item_id = ANY($1)", &without)
        .execute(&mut **transaction)
        .await?;
    let saved = sqlx::query!(
        "INSERT INTO item_files (item_id, size, file_modified, container, width, height,
             total_bitrate, has_subtitles, transport_timestamp, peak_bitrate, sidecar_files,
             hidden_sidecars)
         SELECT id, size, modified, container, width, height, bitrate, subtitles,
             stamp, peak,
             ARRAY(SELECT jsonb_array_elements_text(sidecars::jsonb)),
             ARRAY(SELECT jsonb_array_elements_text(hidden::jsonb))
         FROM unnest($1::uuid[], $2::int8[], $3::timestamptz[], $4::text[],
             $5::int4[], $6::int4[], $7::int4[], $8::bool[], $9::text[], $10::int4[],
             $11::text[], $12::text[])
             AS u(id, size, modified, container, width, height, bitrate, subtitles,
                 stamp, peak, sidecars, hidden)
         ON CONFLICT (item_id) DO UPDATE SET
             size = EXCLUDED.size, file_modified = EXCLUDED.file_modified,
             container = EXCLUDED.container, width = EXCLUDED.width,
             height = EXCLUDED.height, total_bitrate = EXCLUDED.total_bitrate,
             has_subtitles = EXCLUDED.has_subtitles,
             transport_timestamp = EXCLUDED.transport_timestamp,
             peak_bitrate = EXCLUDED.peak_bitrate,
             sidecar_files = EXCLUDED.sidecar_files,
             hidden_sidecars = EXCLUDED.hidden_sidecars
         WHERE ROW(item_files.*) IS DISTINCT FROM ROW(EXCLUDED.*)",
        &ids,
        &size as &[Option<i64>],
        &modified as &[Option<DateTime<Utc>>],
        &container as &[Option<&str>],
        &width as &[Option<i32>],
        &height as &[Option<i32>],
        &bitrate as &[Option<i32>],
        &subtitles,
        &timestamps as &[Option<&str>],
        &peak as &[Option<i32>],
        &sidecars,
        &hidden,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(deleted.rows_affected() + saved.rows_affected())
}

/// Stores the measured loudness of `items` that have one (`Item::lufs`);
/// the rest keep theirs.
pub(crate) async fn save_loudness(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let mut ids = Vec::new();
    let mut lufs = Vec::new();
    for item in items {
        if let Some(measured) = item.lufs {
            ids.push(item.id.as_uuid());
            lufs.push(measured);
        }
    }
    let saved = sqlx::query!(
        "INSERT INTO item_loudness (item_id, lufs)
         SELECT * FROM unnest($1::uuid[], $2::real[])
         ON CONFLICT (item_id) DO UPDATE SET lufs = EXCLUDED.lufs",
        &ids,
        &lufs,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(saved.rows_affected())
}
