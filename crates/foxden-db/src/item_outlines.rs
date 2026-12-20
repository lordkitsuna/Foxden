//! `ItemRepository::outlines`: the items a query matches with only what
//! choosing among them needs (Next Up over many series' episodes,
//! Latest's grouping), not the lists, files and images a full item
//! carries.

use foxden_core::EpisodeData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use sqlx::Row;
use uuid::Uuid;

use crate::Error;
use crate::ItemQuery;
use crate::ItemRepository;
use crate::TotalCount;
use crate::known_libraries;

impl ItemRepository<'_> {
    /// The items `query` matches, in its order, as outlines: id, kind,
    /// names, parent, series and season links, numbers, `is_folder`,
    /// `is_virtual`, the date added, the user data key and the episode
    /// data; everything else is left as `Item::new` makes it. For
    /// choosing among many items before loading the chosen ones in full.
    ///
    /// # Errors
    /// A query fails or a stored kind is unknown.
    pub async fn outlines(&self, query: &ItemQuery) -> Result<Vec<Item>, Error> {
        let mut snapshot = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let query = known_libraries::fill(&mut *snapshot, query).await?;
        let mut page_sql = query.page_sql(TotalCount::Skip);
        let rows = page_sql.build().fetch_all(&mut *snapshot).await?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            ids.push(row.try_get::<Uuid, _>("id")?);
        }
        let outlines = sqlx::query!(
            r#"SELECT i.id, i.kind, i.name, i.sort_name, i.parent_id, i.series_id, i.season_id,
                   i.is_folder, i.is_virtual, i.date_created,
                   i.index_number, i.parent_index_number, i.user_data_key,
                   e.item_id IS NOT NULL AS "has_episode!",
                   e.index_number_end AS "index_number_end?",
                   e.airs_before_season AS "airs_before_season?",
                   e.airs_after_season AS "airs_after_season?",
                   e.airs_before_episode AS "airs_before_episode?"
               FROM unnest($1::uuid[]) WITH ORDINALITY AS wanted (id, position)
               JOIN items i ON i.id = wanted.id
               LEFT JOIN episodes e ON e.item_id = i.id
               ORDER BY wanted.position"#,
            &ids,
        )
        .fetch_all(&mut *snapshot)
        .await?;
        snapshot.commit().await?;
        let mut items = Vec::with_capacity(outlines.len());
        for row in outlines {
            let kind = row.kind.parse::<ItemKind>()?;
            let mut item = Item::new(ItemId::from_uuid(row.id), kind, &row.name);
            item.names.sort_name = row.sort_name;
            item.links.parent_id = row.parent_id.map(ItemId::from_uuid);
            item.links.series_id = row.series_id.map(ItemId::from_uuid);
            item.links.season_id = row.season_id.map(ItemId::from_uuid);
            item.is_folder = row.is_folder;
            item.is_virtual = row.is_virtual;
            item.dates.date_created = row.date_created;
            item.index_number = row.index_number;
            item.parent_index_number = row.parent_index_number;
            item.user_data_key = row.user_data_key;
            item.episode = row.has_episode.then_some(EpisodeData {
                index_number_end: row.index_number_end,
                airs_before_season: row.airs_before_season,
                airs_after_season: row.airs_after_season,
                airs_before_episode: row.airs_before_episode,
            });
            items.push(item);
        }
        Ok(items)
    }
}
