//! `SyncPlayController`'s requests within a group (all
//! `SyncPlayIsInGroup`, 204): queue changes, playback, members' player
//! reports. A request from a session in no group is answered with
//! `NotInGroup` over its socket, as in Jellyfin. A request names at most
//! `MAX_QUEUE_LENGTH` items or entries: the rest are left out, as the
//! playlist holds no more (still 204).

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_model::JfGuid;
use foxden_model::generated::enums::GroupQueueMode;
use foxden_model::generated::enums::GroupRepeatMode;
use foxden_model::generated::enums::GroupShuffleMode;
use foxden_model::generated::objects::BufferRequestDto;
use foxden_model::generated::objects::IgnoreWaitRequestDto;
use foxden_model::generated::objects::MovePlaylistItemRequestDto;
use foxden_model::generated::objects::NextItemRequestDto;
use foxden_model::generated::objects::PingRequestDto;
use foxden_model::generated::objects::PlayRequestDto;
use foxden_model::generated::objects::PreviousItemRequestDto;
use foxden_model::generated::objects::QueueRequestDto;
use foxden_model::generated::objects::ReadyRequestDto;
use foxden_model::generated::objects::RemoveFromPlaylistRequestDto;
use foxden_model::generated::objects::SeekRequestDto;
use foxden_model::generated::objects::SetPlaylistItemRequestDto;
use foxden_model::generated::objects::SetRepeatModeRequestDto;
use foxden_model::generated::objects::SetShuffleModeRequestDto;
use foxden_sync_play::Delivery;
use foxden_sync_play::MAX_QUEUE_LENGTH;
use foxden_sync_play::Message;
use foxden_sync_play::PlayerReport;
use foxden_sync_play::PlaylistItemId;
use foxden_sync_play::QueueMode;
use foxden_sync_play::QueuedItem;
use foxden_sync_play::RepeatMode;
use foxden_sync_play::Request;
use foxden_sync_play::ShuffleMode;
use foxden_sync_play::Ticks;
use serde::de::DeserializeOwned;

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

/// The request routes.
pub const SYNC_PLAY_REQUEST_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::POST, "/SyncPlay/SetNewQueue", |filter| {
        routing::on(filter, set_new_queue)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/SetPlaylistItem", |filter| {
        routing::on(filter, set_playlist_item)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/RemoveFromPlaylist", |filter| {
        routing::on(filter, remove_from_playlist)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/MovePlaylistItem", |filter| {
        routing::on(filter, move_playlist_item)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Queue", |filter| {
        routing::on(filter, queue)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Unpause", |filter| {
        routing::on(filter, unpause)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Pause", |filter| {
        routing::on(filter, pause)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Stop", |filter| {
        routing::on(filter, stop)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Seek", |filter| {
        routing::on(filter, seek)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Buffering", |filter| {
        routing::on(filter, buffering)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Ready", |filter| {
        routing::on(filter, ready)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/SetIgnoreWait", |filter| {
        routing::on(filter, set_ignore_wait)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/NextItem", |filter| {
        routing::on(filter, next_item)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/PreviousItem", |filter| {
        routing::on(filter, previous_item)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/SetRepeatMode", |filter| {
        routing::on(filter, set_repeat_mode)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/SetShuffleMode", |filter| {
        routing::on(filter, set_shuffle_mode)
    }),
    ApiRoute::new(Method::POST, "/SyncPlay/Ping", |filter| {
        routing::on(filter, ping)
    }),
];

/// The request's handler arguments.
struct Call {
    state: AppState,
    caller: SyncPlayCaller,
}

impl Call {
    async fn new(
        state: AppState,
        authorized: &Authorized<IgnoreParentalControl>,
        origin: &ClientOrigin,
    ) -> Result<Self, ApiError> {
        let caller = sync_play_access::caller(&state, authorized, origin, Need::Member).await?;
        Ok(Self { state, caller })
    }

    /// Hands `request` to the caller's group; 204.
    fn send(&self, request: Request) -> Response {
        let session_id = self.caller.session_id();
        self.state
            .sync_play
            .change(&self.state, Utc::now(), |groups, now, out| {
                groups.handle(&session_id, request, now, out);
            });
        StatusCode::NO_CONTENT.into_response()
    }

    /// The first `MAX_QUEUE_LENGTH` of `ids` as queue items, when every
    /// member may see them (else the caller hears `LibraryAccessDenied`,
    /// where Jellyfin stays silent).
    async fn items(&self, ids: &[JfGuid]) -> Result<Option<Vec<QueuedItem>>, ApiError> {
        let ids = &ids[..ids.len().min(MAX_QUEUE_LENGTH)];
        let session_id = self.caller.session_id();
        let group = self.state.sync_play.read(|groups| {
            groups
                .group_of(&session_id)
                .map(|group| (group.id(), group.user_ids()))
        });
        let Some((group_id, users)) = group else {
            return Ok(Some(Vec::new()));
        };
        let mut item_ids = Vec::with_capacity(ids.len());
        for id in ids {
            item_ids.push(ItemId::from_uuid(id.into_uuid()));
        }
        let items = sync_play_access::queue_items(&self.state, &item_ids, &users).await?;
        if items.is_none() {
            let denied = Delivery {
                session_id,
                group_id: Some(group_id),
                message: Message::LibraryAccessDenied,
            };
            sync_play_hub::deliver(&self.state, &[denied]);
        }
        Ok(items)
    }
}

fn body<T: DeserializeOwned>(body: Result<JsonBody<T>, JsonBodyRejection>) -> Result<T, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("requestData"))?;
    Ok(request)
}

fn entry(id: JfGuid) -> PlaylistItemId {
    PlaylistItemId::from_uuid(id.into_uuid())
}

fn index(index: i32) -> usize {
    usize::try_from(index).unwrap_or(0)
}

/// `SetNewQueue`.
async fn set_new_queue(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<PlayRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let Ok(position) = usize::try_from(request.playing_item_position) else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let Some(items) = call.items(&request.playing_queue).await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    Ok(call.send(Request::Play {
        items,
        index: position,
        start: Ticks::new(request.start_position_ticks),
    }))
}

/// `Queue`.
async fn queue(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<QueueRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let Some(items) = call.items(&request.item_ids).await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let mode = match request.mode {
        GroupQueueMode::QueueNext => QueueMode::QueueNext,
        GroupQueueMode::Queue => QueueMode::Queue,
    };
    Ok(call.send(Request::Queue { items, mode }))
}

/// `SetPlaylistItem`.
async fn set_playlist_item(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<SetPlaylistItemRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::SetPlaylistItem(entry(request.playlist_item_id))))
}

/// `RemoveFromPlaylist`.
async fn remove_from_playlist(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<RemoveFromPlaylistRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let mut ids = Vec::new();
    for id in request.playlist_item_ids.into_iter().take(MAX_QUEUE_LENGTH) {
        ids.push(entry(id));
    }
    Ok(call.send(Request::RemoveFromPlaylist {
        ids,
        clear_playlist: request.clear_playlist,
        clear_playing_item: request.clear_playing_item,
    }))
}

/// `MovePlaylistItem`.
async fn move_playlist_item(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<MovePlaylistItemRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::MovePlaylistItem {
        id: entry(request.playlist_item_id),
        new_index: index(request.new_index),
    }))
}

/// `Unpause`.
async fn unpause(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    Ok(Call::new(state, &authorized, &origin)
        .await?
        .send(Request::Unpause))
}

/// `Pause`.
async fn pause(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    Ok(Call::new(state, &authorized, &origin)
        .await?
        .send(Request::Pause))
}

/// `Stop`.
async fn stop(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    Ok(Call::new(state, &authorized, &origin)
        .await?
        .send(Request::Stop))
}

/// `Seek`.
async fn seek(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<SeekRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::Seek(Ticks::new(request.position_ticks))))
}

fn report(
    when: foxden_model::JfDateTime,
    position: i64,
    is_playing: bool,
    entry_id: JfGuid,
) -> PlayerReport {
    PlayerReport {
        when: when.into_datetime(),
        position: Ticks::new(position),
        is_playing,
        playlist_item_id: entry(entry_id),
    }
}

/// `Buffering`.
async fn buffering(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<BufferRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let report = report(
        request.when,
        request.position_ticks,
        request.is_playing,
        request.playlist_item_id,
    );
    Ok(call.send(Request::Buffer(report)))
}

/// `Ready`.
async fn ready(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<ReadyRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let report = report(
        request.when,
        request.position_ticks,
        request.is_playing,
        request.playlist_item_id,
    );
    Ok(call.send(Request::Ready(report)))
}

/// `SetIgnoreWait`.
async fn set_ignore_wait(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<IgnoreWaitRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::IgnoreWait(request.ignore_wait)))
}

/// `NextItem`.
async fn next_item(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<NextItemRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::NextItem(entry(request.playlist_item_id))))
}

/// `PreviousItem`.
async fn previous_item(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<PreviousItemRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    Ok(call.send(Request::PreviousItem(entry(request.playlist_item_id))))
}

/// `SetRepeatMode`.
async fn set_repeat_mode(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<SetRepeatModeRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let mode = match request.mode {
        GroupRepeatMode::RepeatOne => RepeatMode::One,
        GroupRepeatMode::RepeatAll => RepeatMode::All,
        GroupRepeatMode::RepeatNone => RepeatMode::None,
    };
    Ok(call.send(Request::SetRepeatMode(mode)))
}

/// `SetShuffleMode`.
async fn set_shuffle_mode(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<SetShuffleModeRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let mode = match request.mode {
        GroupShuffleMode::Shuffle => ShuffleMode::Shuffle,
        GroupShuffleMode::Sorted => ShuffleMode::Sorted,
    };
    Ok(call.send(Request::SetShuffleMode(mode)))
}

/// `Ping`: the member's round trip in milliseconds (the group clamps it;
/// `i64::MIN`, which no `TimeDelta` holds, counts as none).
async fn ping(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    request: Result<JsonBody<PingRequestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let call = Call::new(state, &authorized, &origin).await?;
    let request = body(request)?;
    let round_trip = TimeDelta::try_milliseconds(request.ping).unwrap_or_else(TimeDelta::zero);
    Ok(call.send(Request::Ping(round_trip)))
}
