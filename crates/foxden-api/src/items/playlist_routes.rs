//! `PlaylistsController` without the item lists: creating, reading and
//! updating playlists and their sharing (ADR 0016).

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::PlaylistAccess;
use foxden_core::PlaylistShare;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_model::JfGuid;
use foxden_model::generated::enums;
use foxden_model::generated::objects::CreatePlaylistDto;
use foxden_model::generated::objects::PlaylistCreationResult;
use foxden_model::generated::objects::PlaylistDto;
use foxden_model::generated::objects::PlaylistUserPermissions;
use foxden_model::generated::objects::UpdatePlaylistDto;
use foxden_model::generated::objects::UpdatePlaylistUserDto;
use serde::Deserialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::items::playlist_items;
use crate::users::user_checks;

/// The playlist routes (items in `playlist_item_routes`).
pub const PLAYLIST_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Playlists",
        endpoint: |filter| routing::on(filter, create_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Playlists/{playlistId}",
        endpoint: |filter| routing::on(filter, get_playlist),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Playlists/{playlistId}",
        endpoint: |filter| routing::on(filter, update_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Playlists/{playlistId}/Users",
        endpoint: |filter| routing::on(filter, get_users),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Playlists/{playlistId}/Users/{userId}",
        endpoint: |filter| routing::on(filter, get_user),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Playlists/{playlistId}/Users/{userId}",
        endpoint: |filter| routing::on(filter, update_user),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Playlists/{playlistId}/Users/{userId}",
        endpoint: |filter| routing::on(filter, remove_user),
    },
];

/// The route values of the share routes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareTarget {
    playlist_id: String,
    user_id: String,
}

/// A playlist the caller may see, with its sharing.
pub struct VisiblePlaylist {
    pub item: Item,
    pub access: PlaylistAccess,
}

impl VisiblePlaylist {
    /// The owner, or a user it is shared with who may edit.
    #[must_use]
    pub fn can_edit(&self, user_id: Uuid) -> bool {
        self.access.owner_user_id == user_id
            || self
                .access
                .share_for(user_id)
                .is_some_and(|share| share.can_edit)
    }
}

/// `GetPlaylistForUser`: the playlist if `user_id` may see it.
///
/// # Errors
/// A query fails.
pub async fn playlist_for_user(
    state: &AppState,
    id: ItemId,
    user_id: Uuid,
) -> Result<Option<VisiblePlaylist>, ApiError> {
    // Only playlists have access rows.
    let Some(item) = item_list::item(state, id).await? else {
        return Ok(None);
    };
    let access = state.database.playlist_access().get(id).await?;
    Ok(access
        .filter(|access| access.is_visible_to(user_id))
        .map(|access| VisiblePlaylist { item, access }))
}

/// The caller's playlist, or `NotFound("Playlist not found")`.
///
/// # Errors
/// Not found (404 with that text), or a query fails.
pub async fn caller_playlist(
    state: &AppState,
    negotiation: &Negotiation,
    raw_id: &str,
    caller: Uuid,
) -> Result<Result<VisiblePlaylist, Response>, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("playlistId", raw_id)?);
    match playlist_for_user(state, id, caller).await? {
        Some(playlist) => Ok(Ok(playlist)),
        None => {
            let text = "Playlist not found";
            Ok(Err(user_checks::status_text(
                negotiation,
                StatusCode::NOT_FOUND,
                text,
            )?))
        }
    }
}

/// `POST /Playlists` (`CreatePlaylist`): query values win over the body.
async fn create_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
    body: Result<Option<JsonBody<CreatePlaylistDto>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let body = body
        .map_err(|rejection| rejection.for_parameter("createPlaylistRequest"))?
        .map(|JsonBody(body)| body)
        .unwrap_or_default();
    let mut ids: Vec<ItemId> = params
        .comma_list::<JfGuid>("ids")
        .into_iter()
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    if ids.is_empty() {
        ids = body
            .ids
            .iter()
            .map(|id| ItemId::from_uuid(id.into_uuid()))
            .collect();
    }
    // Too many ids fail before the playlist is made.
    playlist_items::distinct_ids(&ids)?;
    let requested = items_request::optional_guid(&params, "userId")?
        .or_else(|| body.user_id.map(JfGuid::into_uuid));
    let user_id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let name = params
        .get("name")
        .filter(|name| !name.is_empty())
        .map_or(body.name.clone(), str::to_owned);
    if name.is_empty() {
        // `GetValidFilename(null)`.
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let media_type = params
        .optional_enum::<enums::MediaType>("mediaType")
        .or(body.media_type)
        .and_then(|kind| kind.as_str().parse::<MediaType>().ok())
        .filter(|kind| *kind != MediaType::Unknown);
    let media_type = match media_type {
        Some(kind) => kind,
        None => playlist_items::media_type_for(&state, &ids).await?,
    };
    let access = PlaylistAccess {
        owner_user_id: user_id,
        open_access: body.is_public,
        shares: existing_shares(&state, &body.users).await?,
    };
    let mut playlist = new_playlist(&state, &name, media_type).await?;
    state
        .database
        .playlist_access()
        .save(playlist.id, &access)
        .await?;
    let user = find_user(&state, user_id).await?;
    playlist_items::add(&state, &mut playlist, user.as_ref(), &ids).await?;
    negotiation.json(&PlaylistCreationResult {
        id: playlist.id.as_uuid().simple().to_string(),
    })
}

/// The shares naming users that exist (Jellyfin keeps any id; ours must
/// name a user).
async fn existing_shares(
    state: &AppState,
    shares: &[PlaylistUserPermissions],
) -> Result<Vec<PlaylistShare>, ApiError> {
    let ids: Vec<Uuid> = shares
        .iter()
        .map(|share| share.user_id.into_uuid())
        .collect();
    let known = state.database.users().details(&ids).await?;
    let mut kept: Vec<PlaylistShare> = Vec::new();
    for share in shares {
        let user_id = share.user_id.into_uuid();
        let exists = known.iter().any(|user| user.id == user_id);
        if exists && kept.iter().all(|kept| kept.user_id != user_id) {
            kept.push(PlaylistShare {
                user_id,
                can_edit: share.can_edit,
            });
        }
    }
    Ok(kept)
}

async fn find_user(state: &AppState, id: Uuid) -> Result<Option<foxden_db::UserDetails>, ApiError> {
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}

/// Stores a new playlist item under the playlists folder: the folder
/// `<playlists folder>/<valid name>`, with `1` appended while that is
/// taken.
async fn new_playlist(
    state: &AppState,
    name: &str,
    media_type: MediaType,
) -> Result<Item, ApiError> {
    let folder = playlists_folder(state).await?;
    // A name of dots alone (`..`) would name the playlists folder or the
    // one above it, which deleting the playlist would then remove.
    let mut file_name = foxden_core::valid_file_name(name);
    if file_name.trim().trim_matches('.').trim().is_empty() {
        file_name = file_name.replace('.', "_");
        file_name.push('_');
    }
    let base = std::path::Path::new(folder.path.as_deref().unwrap_or_default())
        .join(file_name)
        .to_string_lossy()
        .into_owned();
    let case = state.config.item_path_case();
    let items = state.database.items();
    let mut path = base;
    // Created only where the id is free, so two playlists of one name
    // made at once get two paths.
    let playlist = loop {
        let id = new_id(state, ItemKind::Playlist, &path, case);
        let mut playlist = folder_item(state, id, ItemKind::Playlist, &path, name);
        playlist.media_type = Some(media_type);
        playlist.links.parent_id = Some(folder.id);
        if items.create(&playlist).await? {
            break playlist;
        }
        path.push('1');
    };
    let mut ancestors = items.ancestors(folder.id).await?;
    ancestors.insert(0, folder.id);
    items.set_ancestors(playlist.id, &ancestors).await?;
    Ok(playlist)
}

/// The playlists folder's id, whether or not it is stored yet.
#[must_use]
pub fn playlists_folder_id(state: &AppState) -> ItemId {
    new_id(
        state,
        ItemKind::PlaylistsFolder,
        &playlists_folder_path(state),
        state.config.item_path_case(),
    )
}

fn playlists_folder_path(state: &AppState) -> String {
    state
        .environment
        .paths
        .data_dir
        .join("data")
        .join("playlists")
        .to_string_lossy()
        .into_owned()
}

/// The playlists folder (Jellyfin's `DataPath/playlists`, that is
/// `<program data>/data/playlists`, under the root folder), stored on
/// first use.
///
/// # Errors
/// A query fails.
pub async fn playlists_folder(state: &AppState) -> Result<Item, ApiError> {
    let data_dir = &state.environment.paths.data_dir;
    let case = state.config.item_path_case();
    let path = playlists_folder_path(state);
    let id = playlists_folder_id(state);
    if let Some(folder) = item_list::item(state, id).await? {
        return Ok(folder);
    }
    let root_path = data_dir.join("root").to_string_lossy().into_owned();
    let root = new_id(state, ItemKind::AggregateFolder, &root_path, case);
    let mut folder = folder_item(state, id, ItemKind::PlaylistsFolder, &path, "Playlists");
    folder.links.parent_id = Some(root);
    let items = state.database.items();
    items.save(&folder).await?;
    items.set_ancestors(folder.id, &[root]).await?;
    Ok(folder)
}

/// `GetNewItemId` for a kind with a .NET type and a non-empty path.
fn new_id(state: &AppState, kind: ItemKind, path: &str, case: PathCase) -> ItemId {
    let program_data = state.environment.paths.data_dir.to_string_lossy();
    ItemId::from_key(kind, path, &program_data, case).expect("playlist kinds have a .NET type")
}

/// A folder item made now, with its sort name and keys.
pub fn folder_item(state: &AppState, id: ItemId, kind: ItemKind, path: &str, name: &str) -> Item {
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.is_folder = true;
    let now = Utc::now();
    item.dates.date_created = now;
    item.dates.date_modified = now;
    item.names.sort_name = sort_name(state, &item);
    item.presentation_unique_key = Some(foxden_core::base_presentation_key(id));
    item
}

/// The sort name of the folder `item` as named now (`CreateSortName`
/// with the server's sort settings; a forced sort name wins).
fn sort_name(state: &AppState, item: &Item) -> String {
    let server = state.config.server();
    let options = SortOptions {
        remove_words: &server.sort_remove_words,
        remove_characters: &server.sort_remove_characters,
        replace_characters: &server.sort_replace_characters,
    };
    let input = SortInput {
        kind: item.kind,
        name: &item.names.name,
        forced: item.names.forced_sort_name.as_deref(),
        parent_index_number: item.parent_index_number,
        index_number: item.index_number,
    };
    foxden_core::sort_name(&input, &options)
}

/// `GET /Playlists/{playlistId}` (`GetPlaylist`): sharing and the ids of
/// the items in it that still exist and that the caller may see
/// (stricter than Jellyfin, which lists hidden ones too).
async fn get_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let playlist = match caller_playlist(&state, &negotiation, &raw_id, caller).await? {
        Ok(playlist) => playlist,
        Err(response) => return Ok(response),
    };
    let children = state
        .database
        .linked_children()
        .children(playlist.item.id)
        .await?;
    let user = if caller.is_nil() {
        None
    } else {
        user_checks::find_user(&state, caller).await?
    };
    let existing = match &user {
        Some(user) => {
            let query = ItemQuery {
                ids: children.clone(),
                restrictions: Some(ContentRestrictions::for_user(user)),
                total_count: TotalCount::Skip,
                ..ItemQuery::default()
            };
            state.database.items().query(&query).await?.items
        }
        None => state.database.items().get_many(&children).await?,
    };
    let mut item_ids = Vec::new();
    for child in children {
        if existing.iter().any(|item| item.id == child) {
            item_ids.push(JfGuid::from(child.as_uuid()));
        }
    }
    negotiation.json(&PlaylistDto {
        item_ids,
        open_access: playlist.access.open_access,
        shares: shares_dto(&playlist.access),
    })
}

fn shares_dto(access: &PlaylistAccess) -> Vec<PlaylistUserPermissions> {
    access
        .shares
        .iter()
        .map(|share| share_dto(*share))
        .collect()
}

fn share_dto(share: PlaylistShare) -> PlaylistUserPermissions {
    PlaylistUserPermissions {
        can_edit: share.can_edit,
        user_id: JfGuid::from(share.user_id),
    }
}

/// `POST /Playlists/{playlistId}` (`UpdatePlaylist`): 204.
async fn update_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    body: Result<JsonBody<UpdatePlaylistDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(update) =
        body.map_err(|rejection| rejection.for_parameter("updatePlaylistRequest"))?;
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let mut playlist = match caller_playlist(&state, &negotiation, &raw_id, caller).await? {
        Ok(playlist) => playlist,
        Err(response) => return Ok(response),
    };
    if !playlist.can_edit(caller) {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    if let Some(ids) = &update.ids {
        let ids: Vec<ItemId> = ids
            .iter()
            .map(|id| ItemId::from_uuid(id.into_uuid()))
            .collect();
        // Too many ids fail before the playlist is emptied.
        playlist_items::distinct_ids(&ids)?;
        state
            .database
            .linked_children()
            .set_children(playlist.item.id, &[])
            .await?;
        let user = find_user(&state, caller).await?;
        playlist_items::add(&state, &mut playlist.item, user.as_ref(), &ids).await?;
    }
    if let Some(name) = &update.name {
        // Jellyfin's `Name` setter drops the sort name, made again from
        // the new name.
        playlist.item.names.name.clone_from(name);
        playlist.item.names.sort_name = sort_name(&state, &playlist.item);
        state.database.items().save(&playlist.item).await?;
    }
    if let Some(users) = &update.users {
        playlist.access.shares = existing_shares(&state, users).await?;
    }
    if let Some(public) = update.is_public {
        playlist.access.open_access = public;
    }
    let repository = state.database.playlist_access();
    repository.save(playlist.item.id, &playlist.access).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /Playlists/{playlistId}/Users` (`GetPlaylistUsers`): the owner
/// only.
async fn get_users(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let playlist = match caller_playlist(&state, &negotiation, &raw_id, caller).await? {
        Ok(playlist) => playlist,
        Err(response) => return Ok(response),
    };
    if playlist.access.owner_user_id != caller {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    negotiation.json(&shares_dto(&playlist.access))
}

/// `GET /Playlists/{playlistId}/Users/{userId}` (`GetPlaylistUser`): the
/// owner always gets their own full rights (whoever was asked about);
/// others see a share if they may edit or ask about themselves.
async fn get_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(target): Path<ShareTarget>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &target.user_id)?;
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let playlist = match caller_playlist(&state, &negotiation, &target.playlist_id, caller).await? {
        Ok(playlist) => playlist,
        Err(response) => return Ok(response),
    };
    if playlist.access.owner_user_id == caller {
        return negotiation.json(&share_dto(PlaylistShare {
            user_id: caller,
            can_edit: true,
        }));
    }
    let caller_edits = playlist
        .access
        .share_for(caller)
        .is_some_and(|share| share.can_edit);
    if !caller_edits && user_id != caller {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    match playlist.access.share_for(user_id) {
        Some(share) => negotiation.json(&share_dto(share)),
        None => {
            let text = "User permissions not found";
            user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, text)
        }
    }
}

/// `POST /Playlists/{playlistId}/Users/{userId}` (`UpdatePlaylistUser`):
/// the owner shares the playlist (again) with a user, last in the list.
/// Jellyfin fails (500) unless that user can already see the playlist.
async fn update_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(target): Path<ShareTarget>,
    negotiation: Negotiation,
    body: Result<Option<JsonBody<UpdatePlaylistUserDto>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let update = body
        .map_err(|rejection| rejection.for_parameter("updatePlaylistUserRequest"))?
        .map(|JsonBody(update)| update)
        .unwrap_or_default();
    let user_id = user_checks::route_guid("userId", &target.user_id)?;
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let mut playlist =
        match caller_playlist(&state, &negotiation, &target.playlist_id, caller).await? {
            Ok(playlist) => playlist,
            Err(response) => return Ok(response),
        };
    if playlist.access.owner_user_id != caller {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    if find_user(&state, user_id).await?.is_none() {
        // Jellyfin stores a share for any id; ours must name a user.
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let shares = &mut playlist.access.shares;
    shares.retain(|share| share.user_id != user_id);
    shares.push(PlaylistShare {
        user_id,
        can_edit: update.can_edit.unwrap_or(false),
    });
    let repository = state.database.playlist_access();
    repository.save(playlist.item.id, &playlist.access).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Playlists/{playlistId}/Users/{userId}`
/// (`RemoveUserFromPlaylist`): the owner or an editor removes a share.
async fn remove_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(target): Path<ShareTarget>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &target.user_id)?;
    let caller = user_checks::principal_user_id(&authorized.auth.info);
    let mut playlist =
        match caller_playlist(&state, &negotiation, &target.playlist_id, caller).await? {
            Ok(playlist) => playlist,
            Err(response) => return Ok(response),
        };
    if !playlist.can_edit(caller) {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    if playlist.access.share_for(user_id).is_none() {
        let text = "User permissions not found";
        return user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, text);
    }
    playlist
        .access
        .shares
        .retain(|share| share.user_id != user_id);
    let repository = state.database.playlist_access();
    repository.save(playlist.item.id, &playlist.access).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
