//! An item's images (`item_images`): loaded for a batch of items with one
//! query, saved for a batch with one statement that leaves rows already
//! right untouched.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::HiddenImage;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::Error;

/// Fills the images of `items` (indexed by id) from the database, in
/// order within each kind.
pub(crate) async fn load_images(
    connection: &mut PgConnection,
    items: &mut [Item],
    index: &HashMap<Uuid, usize>,
) -> Result<(), Error> {
    let ids: Vec<Uuid> = items.iter().map(|item| item.id.as_uuid()).collect();
    let rows = sqlx::query!(
        "SELECT item_id, image_type, path, date_modified, width, height, blurhash, source
         FROM item_images WHERE item_id = ANY($1) ORDER BY item_id, image_type, image_index",
        &ids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in rows {
        // The table's check only admits `ImageType` names.
        let (Ok(kind), Ok(source)) = (
            row.image_type.parse::<ImageType>(),
            row.source.parse::<ImageSource>(),
        ) else {
            continue;
        };
        items[index[&row.item_id]].images.push(ItemImage {
            kind,
            path: row.path,
            date_modified: row.date_modified,
            width: row.width,
            height: row.height,
            blurhash: row.blurhash,
            source,
        });
    }
    let hidden = sqlx::query!(
        "SELECT item_id, image_type, path FROM hidden_images WHERE item_id = ANY($1)
         ORDER BY item_id, image_type, path",
        &ids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in hidden {
        let Ok(kind) = row.image_type.parse::<ImageType>() else {
            continue;
        };
        items[index[&row.item_id]].hidden_images.push(HiddenImage {
            kind,
            path: row.path,
        });
    }
    Ok(())
}

/// The wanted rows, as columns.
#[derive(Default)]
struct ImageColumns<'a> {
    item_ids: Vec<Uuid>,
    kinds: Vec<&'static str>,
    indexes: Vec<i32>,
    paths: Vec<&'a str>,
    dates: Vec<Option<DateTime<Utc>>>,
    widths: Vec<i32>,
    heights: Vec<i32>,
    blurhashes: Vec<Option<&'a str>>,
    sources: Vec<&'static str>,
}

fn image_columns(items: &[Item]) -> ImageColumns<'_> {
    let mut columns = ImageColumns::default();
    for item in items {
        let mut counts: HashMap<ImageType, i32> = HashMap::new();
        for image in &item.images {
            let count = counts.entry(image.kind).or_insert(0);
            columns.item_ids.push(item.id.as_uuid());
            columns.kinds.push(image.kind.as_str());
            columns.indexes.push(*count);
            columns.paths.push(&image.path);
            columns.dates.push(image.date_modified);
            columns.widths.push(image.width);
            columns.heights.push(image.height);
            columns.blurhashes.push(image.blurhash.as_deref());
            columns.sources.push(image.source.as_str());
            *count += 1;
        }
    }
    columns
}

/// Makes the images of `items` (`ids`) match their lists; returns how many
/// rows were written.
pub(crate) async fn save_images(
    connection: &mut PgConnection,
    ids: &[Uuid],
    items: &[Item],
) -> Result<u64, Error> {
    let columns = image_columns(items);
    let written = sqlx::query_scalar!(
        r#"WITH wanted AS (
               SELECT * FROM unnest($2::uuid[], $3::text[], $4::integer[], $5::text[],
                   $6::timestamptz[], $7::integer[], $8::integer[], $9::text[], $10::text[])
                   AS wanted (item_id, image_type, image_index, path, date_modified, width,
                       height, blurhash, source)
           ), removed AS (
               DELETE FROM item_images old WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted WHERE wanted.item_id = old.item_id
                       AND wanted.image_type = old.image_type
                       AND wanted.image_index = old.image_index)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_images (item_id, image_type, image_index, path, date_modified,
                   width, height, blurhash, source)
               SELECT * FROM wanted
               ON CONFLICT (item_id, image_type, image_index) DO UPDATE SET
                   path = EXCLUDED.path,
                   date_modified = EXCLUDED.date_modified,
                   width = EXCLUDED.width,
                   height = EXCLUDED.height,
                   blurhash = EXCLUDED.blurhash,
                   source = EXCLUDED.source
               WHERE (item_images.path, item_images.date_modified, item_images.width,
                      item_images.height, item_images.blurhash, item_images.source)
                   IS DISTINCT FROM (EXCLUDED.path, EXCLUDED.date_modified, EXCLUDED.width,
                      EXCLUDED.height, EXCLUDED.blurhash, EXCLUDED.source)
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        ids,
        &columns.item_ids,
        &columns.kinds as &[&str],
        &columns.indexes,
        &columns.paths as &[&str],
        &columns.dates as &[Option<DateTime<Utc>>],
        &columns.widths,
        &columns.heights,
        &columns.blurhashes as &[Option<&str>],
        &columns.sources as &[&str],
    )
    .fetch_one(&mut *connection)
    .await?;
    let hidden = save_hidden(connection, ids, items).await?;
    Ok(written.unsigned_abs() + hidden)
}

/// Makes the hidden images of `items` (`ids`) match their lists.
async fn save_hidden(
    connection: &mut PgConnection,
    ids: &[Uuid],
    items: &[Item],
) -> Result<u64, Error> {
    let mut item_ids = Vec::new();
    let mut kinds = Vec::new();
    let mut paths = Vec::new();
    for item in items {
        for hidden in &item.hidden_images {
            item_ids.push(item.id.as_uuid());
            kinds.push(hidden.kind.as_str());
            paths.push(hidden.path.as_str());
        }
    }
    let written = sqlx::query_scalar!(
        r#"WITH wanted AS (
               SELECT DISTINCT * FROM unnest($2::uuid[], $3::text[], $4::text[])
                   AS wanted (item_id, image_type, path)
           ), removed AS (
               DELETE FROM hidden_images old WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted WHERE wanted.item_id = old.item_id
                       AND wanted.image_type = old.image_type AND wanted.path = old.path)
               RETURNING 1
           ), saved AS (
               INSERT INTO hidden_images (item_id, image_type, path)
               SELECT * FROM wanted
               ON CONFLICT DO NOTHING
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        ids,
        &item_ids,
        &kinds as &[&str],
        &paths as &[&str],
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(written.unsigned_abs())
}
