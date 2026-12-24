//! `ItemAncestors`: an item's ancestor list, and the incremental writes of
//! the `item_ancestors` closure table.

use foxden_core::ItemId;
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::Error;

/// An item and its ancestors, direct parent first, then upwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemAncestors {
    pub item: ItemId,
    pub ancestors: Vec<ItemId>,
}

/// Makes each item's own ancestor rows match its list: rows that are no
/// longer wanted are deleted, new ones inserted, changed depths updated,
/// and rows already right are not touched, not even locked (they never
/// reach `ON CONFLICT DO UPDATE`, which locks every row it meets, its
/// `WHERE` false or not). Descendants of the items are not changed.
/// Returns how many rows were written.
pub(crate) async fn save_ancestor_rows<'e, E: PgExecutor<'e>>(
    executor: E,
    batch: &[ItemAncestors],
) -> Result<u64, Error> {
    let mut items = Vec::with_capacity(batch.len());
    let mut item_ids = Vec::new();
    let mut ancestor_ids = Vec::new();
    let mut depths = Vec::new();
    for entry in batch {
        items.push(entry.item.as_uuid());
        for (depth, ancestor) in (1..).zip(&entry.ancestors) {
            item_ids.push(entry.item.as_uuid());
            ancestor_ids.push(ancestor.as_uuid());
            depths.push(depth);
        }
    }
    let written = sqlx::query_scalar!(
        r#"WITH wanted AS (
               SELECT * FROM unnest($2::uuid[], $3::uuid[], $4::int4[])
                   AS wanted (item_id, ancestor_id, depth)
           ), removed AS (
               DELETE FROM item_ancestors old
               WHERE old.item_id = ANY($1)
                   AND NOT EXISTS (SELECT 1 FROM wanted
                       WHERE wanted.item_id = old.item_id
                           AND wanted.ancestor_id = old.ancestor_id)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_ancestors (item_id, ancestor_id, depth)
               SELECT item_id, ancestor_id, depth FROM wanted
               WHERE NOT EXISTS (SELECT 1 FROM item_ancestors kept
                   WHERE kept.item_id = wanted.item_id
                       AND kept.ancestor_id = wanted.ancestor_id
                       AND kept.depth = wanted.depth)
               ON CONFLICT (item_id, ancestor_id) DO UPDATE SET depth = EXCLUDED.depth
               WHERE item_ancestors.depth <> EXCLUDED.depth
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        &items,
        &item_ids,
        &ancestor_ids,
        &depths,
    )
    .fetch_one(executor)
    .await?;
    Ok(written.unsigned_abs())
}

/// Gives `root` the ancestors `ancestors` (direct parent first) and moves
/// its whole subtree with it in one statement: every descendant keeps its
/// ancestors up to `root` and takes `root`'s new ones above. Rows already
/// right are not touched (nor locked, as in `save_ancestor_rows`).
/// Returns how many rows were written.
pub(crate) async fn move_subtree_rows<'e, E: PgExecutor<'e>>(
    executor: E,
    root: ItemId,
    ancestors: &[ItemId],
) -> Result<u64, Error> {
    let ancestors: Vec<Uuid> = ancestors
        .iter()
        .map(|ancestor| ancestor.as_uuid())
        .collect();
    let written = sqlx::query_scalar!(
        r#"WITH subtree AS (
               SELECT $1::uuid AS item_id, 0 AS depth
               UNION ALL
               SELECT item_id, depth FROM item_ancestors WHERE ancestor_id = $1
           ), above AS (
               SELECT ancestor_id, depth::int4 AS depth
               FROM unnest($2::uuid[]) WITH ORDINALITY AS above (ancestor_id, depth)
           ), wanted AS (
               SELECT subtree.item_id, above.ancestor_id, subtree.depth + above.depth AS depth
               FROM subtree CROSS JOIN above
           ), removed AS (
               DELETE FROM item_ancestors old
               USING subtree
               WHERE old.item_id = subtree.item_id AND old.depth > subtree.depth
                   AND NOT EXISTS (SELECT 1 FROM wanted
                       WHERE wanted.item_id = old.item_id
                           AND wanted.ancestor_id = old.ancestor_id)
               RETURNING 1
           ), saved AS (
               INSERT INTO item_ancestors (item_id, ancestor_id, depth)
               SELECT item_id, ancestor_id, depth FROM wanted
               WHERE NOT EXISTS (SELECT 1 FROM item_ancestors kept
                   WHERE kept.item_id = wanted.item_id
                       AND kept.ancestor_id = wanted.ancestor_id
                       AND kept.depth = wanted.depth)
               ON CONFLICT (item_id, ancestor_id) DO UPDATE SET depth = EXCLUDED.depth
               WHERE item_ancestors.depth <> EXCLUDED.depth
               RETURNING 1
           )
           SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM saved) AS "written!""#,
        root.as_uuid(),
        &ancestors,
    )
    .fetch_one(executor)
    .await?;
    Ok(written.unsigned_abs())
}
