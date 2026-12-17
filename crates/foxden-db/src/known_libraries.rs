//! `known_libraries::fill`: marks which of a query's ancestors are
//! libraries before its SQL is built (`ItemQuery::known_libraries`).

use std::borrow::Cow;

use foxden_core::ItemId;
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::Error;
use crate::ItemQuery;
use crate::ParentFilter;

/// `query` with `known_libraries` filled (in its `used_by` query too):
/// the ids among its `Descendants` parent and `ancestor_ids` that name
/// libraries. One small query, and none when it names no ancestors.
///
/// # Errors
/// The query fails.
pub(crate) async fn fill<'q, 'e, E: PgExecutor<'e>>(
    executor: E,
    query: &'q ItemQuery,
) -> Result<Cow<'q, ItemQuery>, Error> {
    let mut candidates = Vec::new();
    collect(query, &mut candidates);
    if candidates.is_empty() {
        return Ok(Cow::Borrowed(query));
    }
    let found = sqlx::query_scalar!("SELECT id FROM libraries WHERE id = ANY($1)", &candidates)
        .fetch_all(executor)
        .await?;
    let found: Vec<ItemId> = found.into_iter().map(ItemId::from_uuid).collect();
    let mut filled = query.clone();
    set(&mut filled, &found);
    Ok(Cow::Owned(filled))
}

fn collect(query: &ItemQuery, candidates: &mut Vec<Uuid>) {
    if let Some(ParentFilter::Descendants(ancestor)) = query.parent {
        candidates.push(ancestor.as_uuid());
    }
    for id in &query.ancestor_ids {
        candidates.push(id.as_uuid());
    }
    if let Some(used_by) = &query.used_by {
        collect(&used_by.items, candidates);
    }
}

fn set(query: &mut ItemQuery, found: &[ItemId]) {
    query.known_libraries = found.to_vec();
    if let Some(used_by) = &mut query.used_by {
        set(&mut used_by.items, found);
    }
}
