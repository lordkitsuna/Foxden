//! Item lookups and DTO lists shared by the item routes.

use std::collections::HashMap;

use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_db::ItemQuery;
use jf_db::TotalCount;
use jf_model::generated::enums::CollectionType;
use jf_model::generated::objects::BaseItemDto;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::item_dto;
use crate::item_dto::DtoContext;

/// The stored item `id`.
///
/// # Errors
/// The query fails.
pub async fn item(state: &AppState, id: ItemId) -> Result<Option<Item>, ApiError> {
    Ok(state.database.items().get_many(&[id]).await?.pop())
}

/// The root folder of `kind` (`AggregateFolder` or `UserRootFolder`), once
/// a library has been scanned.
///
/// # Errors
/// The query fails.
pub async fn root(state: &AppState, kind: ItemKind) -> Result<Option<Item>, ApiError> {
    let query = ItemQuery {
        include_kinds: vec![kind],
        limit: Some(1),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query(&query).await?.items.pop())
}

/// Orders `items` as `ids` lists them (`SortItemsByRequest`).
pub fn sort_by_request(items: &mut [Item], ids: &[ItemId]) {
    items.sort_by_key(|item| ids.iter().position(|id| *id == item.id));
}

/// The DTOs of `items`, in order.
///
/// # Errors
/// A query fails.
pub async fn item_dtos(
    state: &AppState,
    items: &[Item],
    options: &DtoOptions,
) -> Result<Vec<BaseItemDto>, ApiError> {
    let mut collection_types = HashMap::new();
    if items
        .iter()
        .any(|item| item.kind == ItemKind::CollectionFolder)
    {
        for library in state.database.libraries().all().await? {
            let collection_type = library
                .library_type
                .and_then(|library_type| library_type.as_str().parse::<CollectionType>().ok());
            if let Some(collection_type) = collection_type {
                collection_types.insert(library.id, collection_type);
            }
        }
    }
    let context = DtoContext {
        options,
        server_id: &state.identity.id,
        collection_types: &collection_types,
    };
    Ok(items
        .iter()
        .map(|item| item_dto::base_item_dto(item, &context))
        .collect())
}
