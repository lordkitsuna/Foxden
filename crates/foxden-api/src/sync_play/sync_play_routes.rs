//! `SyncPlayController`'s groups: create, join, leave, list, get
//! (`sync_play_request_routes` has the requests within a group), and
//! `TimeSyncController.GetUtcTime`.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_model::JfDateTime;
use foxden_model::generated::objects::JoinGroupRequestDto;
use foxden_model::generated::objects::NewGroupRequestDto;
use foxden_model::generated::objects::UtcTimeResponse;
use foxden_sync_play::CreatorPlayback;
use foxden_sync_play::Delivery;
use foxden_sync_play::GroupId;
use foxden_sync_play::MAX_QUEUE_LENGTH;
use foxden_sync_play::Message;
use foxden_sync_play::Ticks;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::IgnoreParentalControl;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::sync_play::sync_play_access;
use crate::sync_play::sync_play_access::Need;
use crate::sync_play::sync_play_access::SyncPlayCaller;
use crate::sync_play::sync_play_hub;
use crate::sync_play::sync_play_message;

/// The group routes and `GetUtcTime`.
pub const SYNC_PLAY_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::POST, "/SyncPlay/New", |filter| {
        routing::on(filter, new_group)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Join", |filter| {
        routing::on(filter, join_group)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Leave", |filter| {
        routing::on(filter, leave_group)
    }),
    ApiRoute::new(Method::GET, "/SyncPlay/List", |filter| {
        routing::on(filter, list_groups)
    }),
    ApiRoute::new(Method::GET, "/SyncPlay/{id}", |filter| {
        routing::on(filter, get_group)
    }),
    ApiRoute::new(Method::GET, "/GetUtcTime", |filter| {
        routing::on(filter, utc_time)
    }),
];

/// `POST /SyncPlay/New` (`SyncPlayCreateGroup`): the group, which takes
/// over what the caller plays.
async fn new_group(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<NewGroupRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Create).await?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("requestData"))?;
    let playing = creator_playback(&state, &caller).await?;
    let name = request.group_name.trim().to_owned();
    let info = state
        .sync_play
        .change(&state, Utc::now(), |groups, now, out| {
            groups.create(caller.member(), &name, playing.as_ref(), now, out)
        });
    Ok(Json(sync_play_message::info_dto(&info)).into_response())
}

/// What the creator plays, when it may be shared (`FullNowPlayingItem`
/// and `NowPlayingQueue`).
async fn creator_playback(
    state: &AppState,
    caller: &SyncPlayCaller,
) -> Result<Option<CreatorPlayback>, ApiError> {
    let Some(playing) = caller.session.info().now_playing_item.as_ref() else {
        return Ok(None);
    };
    if playing.id.is_nil() {
        return Ok(None);
    }
    let playing_id = ItemId::from_uuid(playing.id.into_uuid());
    let mut ids = Vec::new();
    for entry in caller.session.queue().iter().take(MAX_QUEUE_LENGTH) {
        ids.push(ItemId::from_uuid(entry.id.into_uuid()));
    }
    if ids.is_empty() {
        ids.push(playing_id);
    }
    let Some(index) = ids.iter().position(|id| *id == playing_id) else {
        return Ok(None);
    };
    let items = sync_play_access::queue_items(state, &ids, &[caller.user.id]).await?;
    let play_state = caller.session.info().play_state.as_ref();
    Ok(items.map(|items| CreatorPlayback {
        items,
        index,
        position: Ticks::new(
            play_state
                .and_then(|state| state.position_ticks)
                .unwrap_or(0),
        ),
        is_paused: play_state.is_some_and(|state| state.is_paused),
    }))
}

/// `POST /SyncPlay/Join` (`SyncPlayJoinGroup`): 204; the caller hears
/// `GroupDoesNotExist` or `LibraryAccessDenied` over its socket. A guest
/// joins its link's group only (403 otherwise).
async fn join_group(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<JoinGroupRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Join).await?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("requestData"))?;
    let group_id = GroupId::from_uuid(request.group_id.into_uuid());
    let items = state
        .sync_play
        .read(|groups| groups.get(group_id).map(foxden_sync_play::Group::item_ids));
    if let Some(items) = items
        && !sync_play_access::can_see(&state, &caller.user, &items).await?
    {
        let denied = Delivery {
            session_id: caller.session_id(),
            group_id: Some(group_id),
            message: Message::LibraryAccessDenied,
        };
        sync_play_hub::deliver(&state, &[denied]);
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let Some(guest) = caller.guest.as_deref() else {
        state
            .sync_play
            .change(&state, Utc::now(), |groups, now, out| {
                groups.join(group_id, caller.member(), now, out);
            });
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let joined = state
        .sync_play
        .change(&state, Utc::now(), |groups, now, out| {
            groups.join_guest(&guest.token, group_id, caller.member(), now, out)
        });
    if !joined {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /SyncPlay/Leave` (`SyncPlayIsInGroup`): 204.
async fn leave_group(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Member).await?;
    let session_id = caller.session_id();
    state
        .sync_play
        .change(&state, Utc::now(), |groups, now, out| {
            groups.leave(&session_id, now, out);
        });
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /SyncPlay/List` (`SyncPlayJoinGroup`): the groups whose queue the
/// caller may see.
async fn list_groups(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Join).await?;
    let listed = state.sync_play.read(|groups| groups.list(Utc::now()));
    let mut visible = Vec::new();
    for group in listed {
        if sync_play_access::can_see(&state, &caller.user, &group.item_ids).await? {
            visible.push(sync_play_message::info_dto(&group.info));
        }
    }
    Ok(Json(visible).into_response())
}

/// `GET /SyncPlay/{id}` (`SyncPlayJoinGroup`): 404 for an unknown group
/// or one whose queue the caller may not see.
async fn get_group(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Join).await?;
    let group_id = GroupId::from_uuid(id);
    let found = state.sync_play.read(|groups| {
        groups
            .get(group_id)
            .map(|group| (group.info(Utc::now()), group.item_ids()))
    });
    let Some((info, items)) = found else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if !sync_play_access::can_see(&state, &caller.user, &items).await? {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    Ok(Json(sync_play_message::info_dto(&info)).into_response())
}

/// `GET /GetUtcTime` (anonymous): when the request arrived and when the
/// answer left, for clients' clock offset.
async fn utc_time() -> Response {
    let received = Utc::now();
    let answer = UtcTimeResponse {
        request_reception_time: JfDateTime::from_datetime(received),
        response_transmission_time: JfDateTime::from_datetime(Utc::now()),
    };
    Json(answer).into_response()
}
