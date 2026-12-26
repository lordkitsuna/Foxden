//! `UserLibraryController.GetLatestMedia` (`GET /Items/Latest`) with
//! `UserViewManager.GetLatestItems`: the newest items of the user's
//! libraries, episodes grouped by series and songs by album.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::LatestGroup;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::CollectionType;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::items::item_list;
use crate::items::items_request;
use crate::items::user_library_routes;

/// The latest items route.
pub const LATEST_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Items/Latest",
    endpoint: |filter| routing::on(filter, get_latest_media),
}];

/// `GET /Users/{userId}/Items/Latest`: obsolete, left out of the spec,
/// still served.
pub const HIDDEN_LATEST_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Users/{userId}/Items/Latest",
    endpoint: |filter| routing::on(filter, get_latest_media),
}];

/// The request after binding.
struct LatestRequest {
    parent_id: Option<ItemId>,
    include: Vec<ItemKind>,
    is_played: Option<bool>,
    limit: u32,
    group_items: bool,
}

/// One entry of the answer: an item, or a container with how many of
/// its new items it stands for.
struct LatestGroupEntry {
    container: Option<ItemId>,
    items: Vec<Item>,
}

/// `GET /Items/Latest`: a JSON array of DTOs; a group's container (a
/// series with several new episodes, an album) has `ChildCount` set to
/// the new items it holds, single items 0.
async fn get_latest_media(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = user_library_routes::target_user(&state, &authorized, target).await?;
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let limit = params.optional::<i32>("limit")?.unwrap_or(20);
    let request = LatestRequest {
        parent_id: items_request::optional_guid(&params, "parentId")?
            .filter(|id| !id.is_nil())
            .map(ItemId::from_uuid),
        include: items_request::kinds(&include),
        // Hidden unless asked for (`HidePlayedInLatest`).
        is_played: params
            .optional_bool("isPlayed")?
            .or_else(|| user.hide_played_in_latest.then_some(false)),
        limit: u32::try_from(limit).unwrap_or(0),
        group_items: params.optional_bool("groupItems")?.unwrap_or(true),
    };
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let items = latest_items(&state, &user, &request).await?;
    let lists = options.item_lists();
    let containers = if request.group_items {
        containers(&state, &items, lists).await?
    } else {
        HashMap::new()
    };
    let groups = group_items(items, &containers, request.limit);
    // Each group shows its container or its newest item: the items are
    // outlines, so the newest ones shown are loaded in full here.
    let mut standalone = Vec::new();
    for group in &groups {
        let container = group.container.and_then(|id| containers.get(&id));
        let shows_container = container
            .is_some_and(|container| group.items.len() > 1 || is_always_shown(container.kind));
        if !shows_container && let Some(first) = group.items.first() {
            standalone.push(first.id);
        }
    }
    let mut loaded: HashMap<ItemId, Item> = HashMap::new();
    for item in state
        .database
        .items()
        .get_many_with(&standalone, lists)
        .await?
    {
        loaded.insert(item.id, item);
    }
    let mut shown = Vec::with_capacity(groups.len());
    let mut child_counts = Vec::with_capacity(groups.len());
    for group in groups {
        let container = group.container.and_then(|id| containers.get(&id));
        match container {
            Some(container) if group.items.len() > 1 || is_always_shown(container.kind) => {
                child_counts.push(i32::try_from(group.items.len()).unwrap_or(i32::MAX));
                shown.push(container.clone());
            }
            _ => {
                let Some(item) = group
                    .items
                    .first()
                    .and_then(|first| loaded.remove(&first.id))
                else {
                    continue;
                };
                child_counts.push(0);
                shown.push(item);
            }
        }
    }
    let mut dtos = item_list::item_dtos(&state, &shown, &options, Some(&user)).await?;
    for (dto, count) in dtos.iter_mut().zip(child_counts) {
        dto.child_count = Some(count);
    }
    negotiation.json(&dtos)
}

/// Containers shown even for one new item. Jellyfin shows only albums
/// so; here series too: a series' new episode is shown as the series
/// (P23 check-in, user decision 2026-12-16), as Jellyfin's window (items
/// no older than the last group's newest) leaves the last series one
/// episode however many were added with it.
fn is_always_shown(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::MusicAlbum | ItemKind::Series)
}

/// `GetLatestItems`: `items` grouped by container in order of their
/// newest item, `limit` groups at most. Folders and items without a
/// container stand alone.
fn group_items(
    items: Vec<Item>,
    containers: &HashMap<ItemId, Item>,
    limit: u32,
) -> Vec<LatestGroupEntry> {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut groups: Vec<LatestGroupEntry> = Vec::new();
    for item in items {
        let container =
            container_id(&item).filter(|id| !item.is_folder && containers.contains_key(id));
        let existing =
            container.and_then(|id| groups.iter_mut().find(|group| group.container == Some(id)));
        match existing {
            Some(group) => group.items.push(item),
            None => groups.push(LatestGroupEntry {
                container,
                items: vec![item],
            }),
        }
        // Checked after adding, as Jellyfin does: limit 0 still gives one.
        if groups.len() >= limit {
            break;
        }
    }
    groups
}

/// `GetItemsForLatestItems`: the candidate items, newest first, as
/// outlines (enough to group them; with a cutoff they run to
/// thousands).
async fn latest_items(
    state: &AppState,
    user: &UserDetails,
    request: &LatestRequest,
) -> Result<Vec<Item>, ApiError> {
    let parents = latest_parents(state, user, request.parent_id).await?;
    if parents.is_empty() {
        return Ok(Vec::new());
    }
    let types = item_list::collection_types(state).await?;
    let parent_types: Vec<CollectionType> = parents
        .iter()
        .filter(|parent| parent.kind == ItemKind::CollectionFolder)
        .filter_map(|parent| types.get(&parent.id).copied())
        .collect();
    let mut query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        ancestor_ids: parents.iter().map(|parent| parent.id).collect(),
        include_kinds: request.include.clone(),
        is_virtual: Some(false),
        is_played: if parent_types.contains(&CollectionType::Music) {
            None
        } else {
            request.is_played
        },
        sort: newest_first(),
        limit: Some(request.limit.saturating_mul(5)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    if request.include.is_empty() {
        query.is_folder = Some(false);
        query.media_types = media_types(&parents, &types);
        if query.media_types.is_empty() {
            query.exclude_kinds = vec![
                ItemKind::Person,
                ItemKind::Studio,
                ItemKind::Year,
                ItemKind::MusicGenre,
                ItemKind::Genre,
            ];
        }
    }
    if request.group_items {
        let group = match parent_types.first() {
            Some(CollectionType::Tvshows) => Some(LatestGroup::Series),
            Some(CollectionType::Music) => Some(LatestGroup::Album),
            _ => None,
        };
        if let Some(group) = group {
            // Enough items for the newest `limit` groups, however many
            // items each holds.
            let repository = state.database.items();
            let cutoff = repository
                .latest_groups_cutoff(&query, group, request.limit)
                .await?;
            let Some(cutoff) = cutoff else {
                return Ok(Vec::new());
            };
            query.min_date_created = Some(cutoff);
            query.limit = None;
        }
    }
    Ok(state.database.items().outlines(&query).await?)
}

/// The folder to look in, else the user's libraries not excluded from
/// "latest" (`LatestItemExcludes`).
async fn latest_parents(
    state: &AppState,
    user: &UserDetails,
    parent_id: Option<ItemId>,
) -> Result<Vec<Item>, ApiError> {
    if let Some(id) = parent_id
        && let Some(parent) = item_list::parent(state, Some(user), id).await?
        && parent.is_folder
    {
        return Ok(vec![parent]);
    }
    let Some(root) = item_list::root_id(state, ItemKind::UserRootFolder).await? else {
        return Ok(Vec::new());
    };
    let excluded: Vec<ItemId> = user
        .preference("LatestItemExcludes")
        .iter()
        .filter_map(|id| id.parse::<JfGuid>().ok())
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    // Only their kinds and ids are read.
    let libraries = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Children(root)),
        is_folder: Some(true),
        exclude_ids: excluded,
        total_count: TotalCount::Skip,
        lists: ItemLists::BASIC,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_items(&libraries).await?)
}

/// Date added, then sort name, then year, all newest or last first.
fn newest_first() -> Vec<SortSpec> {
    [
        ItemSortField::DateCreated,
        ItemSortField::SortName,
        ItemSortField::ProductionYear,
    ]
    .into_iter()
    .map(|field| SortSpec {
        field,
        direction: SortDirection::Descending,
    })
    .collect()
}

/// The media types the parent libraries hold.
fn media_types(parents: &[Item], types: &HashMap<ItemId, CollectionType>) -> Vec<MediaType> {
    let mut media = Vec::new();
    for parent in parents
        .iter()
        .filter(|parent| parent.kind == ItemKind::CollectionFolder)
    {
        let wanted: &[MediaType] = match types.get(&parent.id) {
            Some(CollectionType::Books) => &[MediaType::Book, MediaType::Audio],
            Some(CollectionType::Music) => &[MediaType::Audio],
            Some(CollectionType::Photos | CollectionType::Homevideos) => {
                &[MediaType::Photo, MediaType::Video]
            }
            _ => &[MediaType::Video],
        };
        for media_type in wanted {
            if !media.contains(media_type) {
                media.push(*media_type);
            }
        }
    }
    media
}

/// `LatestItemsIndexContainer`: an episode's series, a song's album, a
/// photo's album (checked against the loaded containers' kinds).
fn container_id(item: &Item) -> Option<ItemId> {
    match item.kind {
        ItemKind::Episode => item.links.series_id,
        ItemKind::Audio | ItemKind::Photo => item.links.parent_id,
        _ => None,
    }
}

/// The containers of `items` that are of the right kind, by id.
async fn containers(
    state: &AppState,
    items: &[Item],
    lists: ItemLists,
) -> Result<HashMap<ItemId, Item>, ApiError> {
    let mut ids: Vec<ItemId> = items.iter().filter_map(container_id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut containers = HashMap::new();
    for container in state.database.items().get_many_with(&ids, lists).await? {
        if matches!(
            container.kind,
            ItemKind::Series | ItemKind::MusicAlbum | ItemKind::PhotoAlbum
        ) {
            containers.insert(container.id, container);
        }
    }
    Ok(containers)
}
