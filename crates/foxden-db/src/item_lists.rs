//! An item's provider ids, values (genres, studios, tags, artists, album
//! artists), people and images: loaded for a batch of items with one query per
//! table (the lists [`ItemLists`] asks for), saved for a batch with set-based
//! statements that leave rows already right untouched.

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemPerson;
use foxden_core::PersonKind;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::Error;
use crate::item_images;

/// The `item_values.kind` of each list, in `ItemValues` field order.
const VALUE_KINDS: [&str; 5] = ["Genre", "Studio", "Tag", "Artist", "AlbumArtist"];

/// The value kinds loaded whatever [`ItemLists`] says.
const ARTIST_KINDS: [&str; 2] = ["Artist", "AlbumArtist"];

/// Which of the items' lists a load fills: a page of DTOs that shows no
/// cast need not read thousands of credits. The item's columns, side rows,
/// images, artists and album artists always come. An item loaded without
/// some list must never be saved: saving makes the stored lists match the
/// item's, so the skipped ones would be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemLists {
    pub provider_ids: bool,
    /// Genres, studios and tags.
    pub genres_studios_tags: bool,
    pub people: bool,
}

impl ItemLists {
    /// Every list: what an item to be changed and saved needs.
    pub const ALL: Self = Self {
        provider_ids: true,
        genres_studios_tags: true,
        people: true,
    };

    /// No optional list: the columns, side rows, images and artists.
    pub const BASIC: Self = Self {
        provider_ids: false,
        genres_studios_tags: false,
        people: false,
    };
}

impl Default for ItemLists {
    /// [`Self::ALL`].
    fn default() -> Self {
        Self::ALL
    }
}

/// Fills the lists of `items` that `lists` asks for from the database.
pub(crate) async fn load_item_lists(
    connection: &mut PgConnection,
    items: &mut [Item],
    lists: ItemLists,
) -> Result<(), Error> {
    let ids: Vec<Uuid> = items.iter().map(|item| item.id.as_uuid()).collect();
    let index: HashMap<Uuid, usize> = ids
        .iter()
        .enumerate()
        .map(|(position, id)| (*id, position))
        .collect();
    if lists.provider_ids {
        let provider_rows = sqlx::query!(
            "SELECT item_id, provider, value FROM item_provider_ids
             WHERE item_id = ANY($1) ORDER BY item_id, provider",
            &ids,
        )
        .fetch_all(&mut *connection)
        .await?;
        for row in provider_rows {
            items[index[&row.item_id]]
                .provider_ids
                .set(&row.provider, &row.value);
        }
    }
    let value_kinds: &[&str] = if lists.genres_studios_tags {
        &VALUE_KINDS
    } else {
        &ARTIST_KINDS
    };
    let value_rows = sqlx::query!(
        "SELECT l.item_id, v.kind, v.value FROM item_value_links l
         JOIN item_values v ON v.id = l.value_id
         WHERE l.item_id = ANY($1) AND v.kind = ANY($2) ORDER BY l.item_id, l.position",
        &ids,
        value_kinds as &[&str],
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in value_rows {
        let values = &mut items[index[&row.item_id]].values;
        let list = match row.kind.as_str() {
            "Genre" => &mut values.genres,
            "Studio" => &mut values.studios,
            "Tag" => &mut values.tags,
            "Artist" => &mut values.artists,
            "AlbumArtist" => &mut values.album_artists,
            _ => continue,
        };
        list.push(row.value);
    }
    if lists.people {
        load_people(connection, items, &ids, &index).await?;
    }
    item_images::load_images(connection, items, &index).await
}

async fn load_people(
    connection: &mut PgConnection,
    items: &mut [Item],
    ids: &[Uuid],
    index: &HashMap<Uuid, usize>,
) -> Result<(), Error> {
    let people_rows = sqlx::query!(
        "SELECT ip.item_id, ip.person_id, p.name, ip.kind, ip.role, ip.sort_order, ip.image_url
         FROM item_people ip JOIN people p ON p.id = ip.person_id
         WHERE ip.item_id = ANY($1) ORDER BY ip.item_id, ip.list_order",
        ids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in people_rows {
        items[index[&row.item_id]].people.push(ItemPerson {
            id: ItemId::from_uuid(row.person_id),
            name: row.name,
            kind: row.kind.parse::<PersonKind>()?,
            role: row.role,
            sort_order: row.sort_order,
            image_url: row.image_url,
        });
    }
    Ok(())
}

/// Saves the provider ids, values and people of a batch. Returns how many
/// rows were written.
pub(crate) async fn save_item_lists(
    connection: &mut PgConnection,
    items: &[Item],
) -> Result<u64, Error> {
    let ids: Vec<Uuid> = items.iter().map(|item| item.id.as_uuid()).collect();
    let mut written = save_provider_ids(connection, &ids, items).await?;
    written += save_values(connection, &ids, items).await?;
    written += save_people(connection, &ids, items).await?;
    written += item_images::save_images(connection, &ids, items).await?;
    Ok(written)
}

async fn save_provider_ids(
    connection: &mut PgConnection,
    ids: &[Uuid],
    items: &[Item],
) -> Result<u64, Error> {
    let mut item_ids = Vec::new();
    let mut providers = Vec::new();
    let mut values = Vec::new();
    for item in items {
        for entry in item.provider_ids.iter() {
            item_ids.push(item.id.as_uuid());
            providers.push(entry.provider.as_str());
            values.push(entry.id.as_str());
        }
    }
    let written = sqlx::query_scalar!(
        r#"WITH wanted AS (
               SELECT * FROM unnest($2::uuid[], $3::text[], $4::text[]) AS wanted (item_id, provider, value)
           ), removed AS (
               DELETE FROM item_provider_ids old WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted
                       WHERE wanted.item_id = old.item_id AND wanted.provider = old.provider)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_provider_ids (item_id, provider, value) SELECT * FROM wanted
               ON CONFLICT (item_id, provider) DO UPDATE SET value = EXCLUDED.value
               WHERE item_provider_ids.value <> EXCLUDED.value
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        ids,
        &item_ids,
        &providers as &[&str],
        &values as &[&str],
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(written.unsigned_abs())
}

/// One wanted `item_value_links` row.
struct ValueLink<'a> {
    item_id: Uuid,
    kind: &'static str,
    value: &'a str,
    position: i32,
}

fn value_links(items: &[Item]) -> Vec<ValueLink<'_>> {
    let mut links = Vec::new();
    for item in items {
        let lists = [
            &item.values.genres,
            &item.values.studios,
            &item.values.tags,
            &item.values.artists,
            &item.values.album_artists,
        ];
        for (kind, list) in VALUE_KINDS.into_iter().zip(lists) {
            let mut seen: Vec<&str> = Vec::new();
            for value in list {
                // A value linked twice would break the link's key.
                if value.is_empty() || seen.contains(&value.as_str()) {
                    continue;
                }
                links.push(ValueLink {
                    item_id: item.id.as_uuid(),
                    kind,
                    value,
                    position: i32::try_from(seen.len()).unwrap_or(i32::MAX),
                });
                seen.push(value);
            }
        }
    }
    links
}

async fn save_values(
    connection: &mut PgConnection,
    ids: &[Uuid],
    items: &[Item],
) -> Result<u64, Error> {
    let links = value_links(items);
    let item_ids: Vec<Uuid> = links.iter().map(|link| link.item_id).collect();
    let kinds: Vec<&str> = links.iter().map(|link| link.kind).collect();
    let values: Vec<&str> = links.iter().map(|link| link.value).collect();
    let clean_values: Vec<String> = links
        .iter()
        .map(|link| foxden_core::clean_name(link.value))
        .collect();
    let positions: Vec<i32> = links.iter().map(|link| link.position).collect();
    // Values are shared between libraries scanned at once: new ones go
    // in sorted, so two scans never wait on each other's in opposite
    // orders, and existing ones are not locked (`DO UPDATE` locks the
    // row even when its `WHERE` leaves it alone: two scans deadlocked on
    // their genres, P24.2f).
    let inserted = sqlx::query!(
        "INSERT INTO item_values (kind, value, clean_value)
         SELECT DISTINCT kind, value, clean_value
         FROM unnest($1::text[], $2::text[], $3::text[]) AS new (kind, value, clean_value)
         ORDER BY kind, value
         ON CONFLICT (kind, value) DO NOTHING",
        &kinds as &[&str],
        &values as &[&str],
        &clean_values,
    )
    .execute(&mut *connection)
    .await?;
    // A row from before migration 0010 holds lower(value) until it is fixed
    // here; only such rows are locked.
    let fixed = sqlx::query!(
        "UPDATE item_values SET clean_value = new.clean_value
         FROM (SELECT DISTINCT kind, value, clean_value
               FROM unnest($1::text[], $2::text[], $3::text[]) AS new (kind, value, clean_value)) new
         WHERE item_values.kind = new.kind AND item_values.value = new.value
           AND item_values.clean_value <> new.clean_value",
        &kinds as &[&str],
        &values as &[&str],
        &clean_values,
    )
    .execute(&mut *connection)
    .await?;
    let written = sqlx::query_scalar!(
        r#"WITH wanted AS (
               SELECT new.item_id, v.id AS value_id, new.position
               FROM unnest($2::uuid[], $3::text[], $4::text[], $5::int4[])
                   AS new (item_id, kind, value, position)
               JOIN item_values v ON v.kind = new.kind AND v.value = new.value
           ), removed AS (
               DELETE FROM item_value_links old WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted
                       WHERE wanted.item_id = old.item_id AND wanted.value_id = old.value_id)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_value_links (item_id, value_id, position) SELECT * FROM wanted
               ON CONFLICT (item_id, value_id) DO UPDATE SET position = EXCLUDED.position
               WHERE item_value_links.position <> EXCLUDED.position
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        ids,
        &item_ids,
        &kinds as &[&str],
        &values as &[&str],
        &positions,
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(inserted.rows_affected() + fixed.rows_affected() + written.unsigned_abs())
}

/// The wanted credit rows, as columns.
#[derive(Default)]
struct PeopleColumns<'a> {
    item_ids: Vec<Uuid>,
    person_ids: Vec<Uuid>,
    names: Vec<&'a str>,
    kinds: Vec<&'static str>,
    roles: Vec<Option<&'a str>>,
    orders: Vec<i32>,
    sort_orders: Vec<Option<i32>>,
    image_urls: Vec<Option<&'a str>>,
}

fn people_columns(items: &[Item]) -> PeopleColumns<'_> {
    let mut columns = PeopleColumns::default();
    for item in items {
        for (order, person) in (0..).zip(&item.people) {
            columns.item_ids.push(item.id.as_uuid());
            columns.person_ids.push(person.id.as_uuid());
            columns.names.push(person.name.as_str());
            columns.kinds.push(person.kind.as_str());
            columns.roles.push(person.role.as_deref());
            columns.orders.push(order);
            columns.sort_orders.push(person.sort_order);
            columns.image_urls.push(person.image_url.as_deref());
        }
    }
    columns
}

async fn save_people(
    connection: &mut PgConnection,
    ids: &[Uuid],
    items: &[Item],
) -> Result<u64, Error> {
    let PeopleColumns {
        item_ids,
        person_ids,
        names,
        kinds,
        roles,
        orders,
        sort_orders,
        image_urls,
    } = people_columns(items);
    // Sorted by name: people are shared between libraries scanned at
    // once (see `save_values`).
    let inserted = sqlx::query!(
        "INSERT INTO people (id, name)
         SELECT id, name FROM (
             SELECT DISTINCT ON (id) id, name FROM unnest($1::uuid[], $2::text[]) AS new (id, name)
         ) new
         ORDER BY name
         ON CONFLICT DO NOTHING",
        &person_ids,
        &names as &[&str],
    )
    .execute(&mut *connection)
    .await?;
    // A known name keeps its stored id, whatever id the caller worked out
    // (ids follow `EnableNormalizedItemByNameIds`, which may have
    // changed since); the worked-out id only for a new name.
    let written = sqlx::query_scalar!(
        r#"WITH given AS (
               SELECT * FROM unnest($2::uuid[], $3::uuid[], $4::text[], $5::text[], $6::int4[], $7::int4[],
                   $8::text[], $9::text[])
                   AS given (item_id, person_id, kind, role, list_order, sort_order, image_url, name)
           ), wanted AS (
               SELECT given.item_id, coalesce(p.id, given.person_id) AS person_id, given.kind,
                   given.role, given.list_order, given.sort_order, given.image_url
               FROM given LEFT JOIN people p ON p.name = given.name
           ), removed AS (
               DELETE FROM item_people old WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted
                       WHERE wanted.item_id = old.item_id AND wanted.list_order = old.list_order)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_people (item_id, person_id, kind, role, list_order, sort_order,
                   image_url)
               SELECT * FROM wanted
               ON CONFLICT (item_id, list_order) DO UPDATE SET
                   person_id = EXCLUDED.person_id, kind = EXCLUDED.kind,
                   role = EXCLUDED.role, sort_order = EXCLUDED.sort_order,
                   image_url = EXCLUDED.image_url
               WHERE ROW(item_people.*) IS DISTINCT FROM ROW(EXCLUDED.*)
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        ids,
        &item_ids,
        &person_ids,
        &kinds as &[&str],
        &roles as &[Option<&str>],
        &orders,
        &sort_orders as &[Option<i32>],
        &image_urls as &[Option<&str>],
        &names as &[&str],
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(inserted.rows_affected() + written.unsigned_abs())
}
