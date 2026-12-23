//! `PlaystateController`'s played and unplayed marks: one item, or every
//! item below a folder.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::generated::objects::UserItemDataDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserDataBatch;
use crate::UserItemTarget;
use crate::events::server_event::UserDataReason;
use crate::events::server_events;
use crate::items::item_list;
use crate::items::user_library_routes;
use crate::rustpiped::rustpiped_history;

/// The played item routes.
pub const PLAYED_ITEMS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/UserPlayedItems/{itemId}",
        endpoint: |filter| routing::on(filter, mark_played),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/UserPlayedItems/{itemId}",
        endpoint: |filter| routing::on(filter, mark_unplayed),
    },
];

/// The obsolete `/Users/{userId}/PlayedItems/{itemId}` forms, left out of
/// the spec and still served.
pub const HIDDEN_PLAYED_ITEMS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/PlayedItems/{itemId}",
        endpoint: |filter| routing::on(filter, mark_played),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/PlayedItems/{itemId}",
        endpoint: |filter| routing::on(filter, mark_unplayed),
    },
];

/// `POST /UserPlayedItems/{itemId}?datePlayed=` (`MarkPlayedItem`).
async fn mark_played(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let date_played = params
        .legacy_date_time("datePlayed")?
        .map(|date| date.into_datetime());
    let (user, item) = user_and_item(&state, &authorized, target).await?;
    let marked = marked_items(&state, &user, &item, Played::Yes).await?;
    let keys = user_data_keys(&marked);
    let turn = state.user_data_changes.turn(user.id).await;
    state
        .database
        .user_data()
        .mark_played(user.id, &keys, date_played, Utc::now())
        .await?;
    drop(turn);
    rustpiped_history::after_marked(&state, user.id, &marked, true);
    server_events::user_data_saved(&state, user.id, &marked, UserDataReason::TogglePlayed);
    negotiation.json(&user_data_dto(&state, &user, &item).await?)
}

/// `DELETE /UserPlayedItems/{itemId}` (`MarkUnplayedItem`).
async fn mark_unplayed(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let (user, item) = user_and_item(&state, &authorized, target).await?;
    let marked = marked_items(&state, &user, &item, Played::No).await?;
    let keys = user_data_keys(&marked);
    let turn = state.user_data_changes.turn(user.id).await;
    state
        .database
        .user_data()
        .mark_unplayed(user.id, &keys)
        .await?;
    drop(turn);
    rustpiped_history::after_marked(&state, user.id, &marked, false);
    server_events::user_data_saved(&state, user.id, &marked, UserDataReason::TogglePlayed);
    negotiation.json(&user_data_dto(&state, &user, &item).await?)
}

/// The user (404 for none) and the item the user may see (404 otherwise,
/// the empty id included).
async fn user_and_item(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    target: UserItemTarget,
) -> Result<(UserDetails, Item), ApiError> {
    let user = user_library_routes::target_user(state, authorized, target).await?;
    let id = target.item_id.filter(|id| !id.is_nil());
    let item = match id {
        Some(id) => item_list::visible_item(state, &user, ItemId::from_uuid(id)).await?,
        None => None,
    };
    let item = item.ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    Ok((user, item))
}

/// Which way an item is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Played {
    Yes,
    No,
}

/// The items to mark: the item, or for a folder every non-folder item
/// below it the user may see (`Folder.MarkPlayed`: missing episodes only
/// for users who display them, never unaired ones; `MarkUnplayed` takes
/// all).
async fn marked_items(
    state: &AppState,
    user: &UserDetails,
    item: &Item,
    played: Played,
) -> Result<Vec<Item>, ApiError> {
    if !item.is_folder {
        return Ok(vec![item.clone()]);
    }
    // Playlists and collections mark their linked items (ADR 0016).
    let (parent, ids) = if matches!(item.kind, ItemKind::Playlist | ItemKind::BoxSet) {
        let children = state.database.linked_children().children(item.id).await?;
        if children.is_empty() {
            return Ok(Vec::new());
        }
        (None, children)
    } else {
        (Some(ParentFilter::Descendants(item.id)), Vec::new())
    };
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent,
        ids,
        is_folder: Some(false),
        is_virtual: (played == Played::Yes && !user.display_missing_episodes).then_some(false),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let today = Utc::now();
    let mut items = state.database.items().query(&query).await?.items;
    if played == Played::Yes {
        items.retain(|child| !is_virtual_unaired(child, today));
    }
    Ok(items)
}

/// The items' user data keys.
fn user_data_keys(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.user_data_key.clone())
        .collect()
}

/// A missing episode that has not aired (`IsUnaired`: premiering today or
/// later).
fn is_virtual_unaired(item: &Item, now: DateTime<Utc>) -> bool {
    item.is_virtual
        && item.kind == ItemKind::Episode
        && item
            .dates
            .premiere_date
            .is_some_and(|premiere| premiere.date_naive() >= now.date_naive())
}

/// `GetUserDataDto(item, user)` after the change.
async fn user_data_dto(
    state: &AppState,
    user: &UserDetails,
    item: &Item,
) -> Result<UserItemDataDto, ApiError> {
    let items = std::slice::from_ref(item);
    let batch = UserDataBatch::load(state, user, items, &DtoOptions::default()).await?;
    Ok(batch.user_data(item, false).0)
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn unaired_means_a_missing_episode_premiering_today_or_later() {
        let now = Utc
            .with_ymd_and_hms(2026, 3, 4, 20, 0, 0)
            .single()
            .expect("a valid time");
        let mut episode = Item::new(
            ItemId::from_uuid(uuid::Uuid::nil()),
            ItemKind::Episode,
            "E1",
        );
        episode.is_virtual = true;
        episode.dates.premiere_date = Some(now - Duration::hours(19));
        assert!(is_virtual_unaired(&episode, now), "earlier today");
        episode.dates.premiere_date = Some(now - Duration::hours(21));
        assert!(!is_virtual_unaired(&episode, now), "yesterday");
        episode.dates.premiere_date = None;
        assert!(!is_virtual_unaired(&episode, now), "no date");
        episode.dates.premiere_date = Some(now + Duration::days(1));
        episode.is_virtual = false;
        assert!(!is_virtual_unaired(&episode, now), "on disk");
        episode.kind = ItemKind::Movie;
        episode.is_virtual = true;
        assert!(!is_virtual_unaired(&episode, now), "not an episode");
    }
}
