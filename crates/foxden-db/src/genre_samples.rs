//! `ItemRepository::genre_samples`: the first items of many genres at
//! once, as a query per genre would find them (the scan's genre
//! collages, one pair of queries instead of one query per genre).

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::Error;
use crate::ItemQuery;
use crate::item_repository;
use crate::item_repository::ItemRepository;
use crate::known_libraries;
use crate::sort_spec;
use crate::value_filters;

impl ItemRepository<'_> {
    /// For each of `genres` (genre or music genre items), the first
    /// `per_genre` items matching `query` that have one of the genre's
    /// names among their genres, in `query`'s order: what `query` with
    /// that genre in `values.genre_ids` and `per_genre` as its limit
    /// gives. Genres without such items are left out.
    ///
    /// # Errors
    /// A query fails or a stored value is not valid.
    pub async fn genre_samples(
        &self,
        query: &ItemQuery,
        genres: &[ItemId],
        per_genre: u32,
    ) -> Result<HashMap<ItemId, Vec<Item>>, Error> {
        use sqlx::Row;

        let mut snapshot = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let query = known_libraries::fill(&mut *snapshot, query).await?;
        let rows = genre_samples_sql(&query, genres, per_genre)
            .build()
            .fetch_all(&mut *snapshot)
            .await?;
        let mut chosen: Vec<(ItemId, ItemId)> = Vec::with_capacity(rows.len());
        for row in &rows {
            chosen.push((
                ItemId::from_uuid(row.try_get::<Uuid, _>("genre_id")?),
                ItemId::from_uuid(row.try_get::<Uuid, _>("id")?),
            ));
        }
        let ids: Vec<ItemId> = chosen.iter().map(|(_, id)| *id).collect();
        let items: HashMap<ItemId, Item> =
            item_repository::fetch_items(&mut snapshot, &ids, query.lists)
                .await?
                .into_iter()
                .map(|item| (item.id, item))
                .collect();
        snapshot.commit().await?;
        let mut samples: HashMap<ItemId, Vec<Item>> = HashMap::new();
        for (genre, id) in chosen {
            if let Some(item) = items.get(&id) {
                samples.entry(genre).or_default().push(item.clone());
            }
        }
        Ok(samples)
    }
}

/// The ids of each genre's first items: the query's joins, filters and
/// order, numbered per genre. A genre's items are those holding a
/// `Genre` value of its clean name (as `ValueFilters::genre_ids` finds
/// them), each once.
fn genre_samples_sql(
    query: &ItemQuery,
    genres: &[ItemId],
    per_genre: u32,
) -> QueryBuilder<Postgres> {
    let mut sql = QueryBuilder::new(
        "SELECT genre_id, id FROM (SELECT genre.genre_id, i.id, row_number() OVER (PARTITION BY genre.genre_id",
    );
    // `push_order` writes ` ORDER BY ...`, which a window takes too.
    sort_spec::push_order(query, query.uses_user_data(), &mut sql);
    sql.push(
        ") AS position FROM items i JOIN (SELECT DISTINCT l.item_id, r.id AS genre_id \
         FROM item_value_links l JOIN item_values v ON v.id = l.value_id AND v.kind = 'Genre' \
         JOIN items r ON r.clean_name = v.clean_value WHERE r.id = ANY(",
    )
    .push_bind(value_filters::uuids(genres))
    .push(")) genre ON genre.item_id = i.id");
    query.push_from_and_filters(&mut sql);
    sql.push(") numbered WHERE position <= ")
        .push_bind(i64::from(per_genre))
        .push(" ORDER BY genre_id, position");
    sql
}
