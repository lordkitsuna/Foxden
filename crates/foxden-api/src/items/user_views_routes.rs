//! `UserViewsController` (`Jellyfin.Api/Controllers/UserViewsController.cs`)
//! with `UserViewManager.GetUserViews`: the user's libraries as home
//! screen views, and the libraries that could be grouped.

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ordinal_ignore_case;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::SpecialViewOptionDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::items::folders_view;
use crate::items::item_list;
use crate::items::playlist_routes;
use crate::items::playlists_view;
use crate::items::user_library_routes;
use crate::users::user_checks;

/// The user view routes.
pub const USER_VIEWS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/UserViews",
        endpoint: |filter| routing::on(filter, get_user_views),
    },
    ApiRoute {
        method: Method::GET,
        path: "/UserViews/GroupingOptions",
        endpoint: |filter| routing::on(filter, get_grouping_options),
    },
];

/// The obsolete forms, left out of the spec and still served.
pub const HIDDEN_USER_VIEWS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/Views",
        endpoint: |filter| routing::on(filter, get_user_views),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}/GroupingOptions",
        endpoint: |filter| routing::on(filter, get_grouping_options),
    },
];

/// `GET /UserViews` (`GetUserViews`): the user's libraries, minus those
/// hidden from "My Media" (`MyMediaExcludes`) unless `includeHidden`, in
/// the user's order (`OrderedViews`), then by sort name.
async fn get_user_views(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    // `?? throw new ResourceNotFoundException()`: 404 from the exception
    // path.
    let user = user_checks::requested_user(&state, &authorized.auth.info, target.user_id).await?;
    let Some(user) = user else {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    };
    let include_hidden = params.optional_bool("includeHidden")?.unwrap_or(false);
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let mut views = user_libraries(&state, &user, options.item_lists()).await?;
    if let Some(folders) = folders_view::view(&state).await? {
        views.push(folders);
    }
    if !include_hidden {
        let hidden = guids(user.preference("MyMediaExcludes"));
        views.retain(|view| !hidden.contains(&view.id.as_uuid()));
    }
    let order = guids(user.preference("OrderedViews"));
    let position = |view: &Item| {
        order
            .iter()
            .position(|id| *id == view.id.as_uuid())
            .unwrap_or(usize::MAX)
    };
    views.sort_by(|left, right| {
        position(left)
            .cmp(&position(right))
            .then_with(|| sort_name_order(left, right))
    });
    let items = item_list::item_dtos(&state, &views, &options, Some(&user)).await?;
    let result = BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    };
    negotiation.json(&result)
}

/// `GET /UserViews/GroupingOptions` (`GetGroupingOptions`): the user's
/// movie, TV and mixed libraries by name, as `{Name, Id}`.
async fn get_grouping_options(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user = user_library_routes::target_user(&state, &authorized, target).await?;
    let types = item_list::collection_types(&state).await?;
    // Only their kinds, names and ids are read.
    let mut options: Vec<SpecialViewOptionDto> = user_libraries(&state, &user, ItemLists::BASIC)
        .await?
        .iter()
        .filter(|library| eligible_for_grouping(library, &types))
        .map(|library| SpecialViewOptionDto {
            id: Some(library.id.as_uuid().simple().to_string()),
            name: Some(library.names.name.clone()),
        })
        .collect();
    options.sort_by(|left, right| {
        let name = |option: &SpecialViewOptionDto| option.name.clone().unwrap_or_default();
        user_checks::name_order(&name(left), &name(right))
    });
    negotiation.json(&options)
}

/// The user root folder's folders the user may see: the libraries, with
/// the lists `lists` asks for.
async fn user_libraries(
    state: &AppState,
    user: &UserDetails,
    lists: ItemLists,
) -> Result<Vec<Item>, ApiError> {
    let Some(root) = item_list::root_id(state, ItemKind::UserRootFolder).await? else {
        return Ok(Vec::new());
    };
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(root)),
        is_folder: Some(true),
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    };
    let mut views = state.database.items().query_items(&query).await?;
    if let Some(folder) = visible_playlists_folder(state, user).await? {
        views.push(playlists_view::view(state, user.id, &folder));
    }
    Ok(views)
}

/// The playlists folder, a child of the root shown as a view of the
/// user's own, when the user may see a playlist in it (`GetUserViews`).
async fn visible_playlists_folder(
    state: &AppState,
    user: &UserDetails,
) -> Result<Option<Item>, ApiError> {
    let id = playlist_routes::playlists_folder_id(state);
    // The view takes only its names and dates.
    let Some(folder) = item_list::basic_item(state, id).await? else {
        return Ok(None);
    };
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(folder.id)),
        include_kinds: vec![ItemKind::Playlist],
        limit: Some(1),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let any = !state.database.items().query_ids(&query).await?.is_empty();
    Ok(any.then_some(folder))
}

/// `UserView.IsEligibleForGrouping`: movie, TV and mixed libraries.
fn eligible_for_grouping(library: &Item, types: &HashMap<ItemId, CollectionType>) -> bool {
    library.kind == ItemKind::CollectionFolder
        && matches!(
            types.get(&library.id),
            None | Some(CollectionType::Movies | CollectionType::Tvshows)
        )
}

/// `SortNameComparer`: sort names compared ordinally, ignoring case.
fn sort_name_order(left: &Item, right: &Item) -> Ordering {
    ordinal_ignore_case::fold(&left.names.sort_name)
        .cmp(&ordinal_ignore_case::fold(&right.names.sort_name))
}

/// The GUIDs among preference values.
fn guids(values: &[String]) -> Vec<Uuid> {
    values
        .iter()
        .filter_map(|value| value.parse::<JfGuid>().ok())
        .map(JfGuid::into_uuid)
        .collect()
}
