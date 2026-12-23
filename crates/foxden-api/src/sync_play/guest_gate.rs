//! `guest_gate`: the one gate guests pass (P21.5, ADR 0066). A request
//! with a guest token reaches only the routes of [`RULES`], the item
//! routes only for the items of its group's queue (pictures also for
//! their albums, seasons and series) and only with a `mediaSourceId` of
//! that item, and the playback controls only when its link lets guests
//! control; every other route answers 403. Behind the gate guests act
//! with their link creator's access, without its administration
//! (`RequestAuth`).

use std::collections::HashMap;
use std::sync::LazyLock;

use axum::extract::FromRequestParts;
use axum::extract::MatchedPath;
use axum::extract::RawPathParams;
use axum::extract::Request;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_sync_play::GuestPass;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::QueryParams;
use crate::dto::media_batch::MediaBatch;
use crate::http::api_router;
use crate::items::items_request;
use crate::playback::playback_info;
use crate::request_credentials;

/// What a guest must have for a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    /// Nothing more (the handler checks the rest, as `SyncPlay/Join`'s
    /// group).
    Nothing,
    /// A link that lets guests control playback.
    Control,
    /// The path parameter is the guest's group.
    Group(&'static str),
    /// The path parameter is an item of the group's queue.
    QueueItem(&'static str),
    /// The path parameter is an item of the queue or its album, season
    /// or series.
    Picture(&'static str),
    /// `Ids` lists only items of the queue.
    QueueIds,
    /// `deviceId` is the guest's own device.
    OwnDevice,
}

/// The routes guests may use.
const RULES: &[(Method, &str, Need)] = &[
    (Method::GET, "/GetUtcTime", Need::Nothing),
    (Method::GET, "/System/Info/Public", Need::Nothing),
    (Method::GET, "/System/Ping", Need::Nothing),
    (Method::GET, "/Branding/Configuration", Need::Nothing),
    (Method::GET, "/Branding/Css", Need::Nothing),
    (Method::GET, "/Branding/Css.css", Need::Nothing),
    (Method::DELETE, "/Videos/ActiveEncodings", Need::OwnDevice),
    (Method::POST, "/SyncPlay/Join", Need::Nothing),
    (Method::POST, "/SyncPlay/Leave", Need::Nothing),
    (Method::POST, "/SyncPlay/Buffering", Need::Nothing),
    (Method::POST, "/SyncPlay/Ready", Need::Nothing),
    (Method::POST, "/SyncPlay/Ping", Need::Nothing),
    (Method::POST, "/SyncPlay/SetIgnoreWait", Need::Nothing),
    (Method::GET, "/SyncPlay/{id}", Need::Group("id")),
    (Method::POST, "/SyncPlay/Pause", Need::Control),
    (Method::POST, "/SyncPlay/Unpause", Need::Control),
    (Method::POST, "/SyncPlay/Stop", Need::Control),
    (Method::POST, "/SyncPlay/Seek", Need::Control),
    (Method::POST, "/SyncPlay/NextItem", Need::Control),
    (Method::POST, "/SyncPlay/PreviousItem", Need::Control),
    (Method::POST, "/SyncPlay/SetPlaylistItem", Need::Control),
    (Method::POST, "/SyncPlay/RemoveFromPlaylist", Need::Control),
    (Method::POST, "/SyncPlay/MovePlaylistItem", Need::Control),
    (Method::POST, "/SyncPlay/SetRepeatMode", Need::Control),
    (Method::POST, "/SyncPlay/SetShuffleMode", Need::Control),
    (Method::GET, "/Items", Need::QueueIds),
    (Method::GET, "/Items/{itemId}", Need::QueueItem("itemId")),
    (
        Method::GET,
        "/Items/{itemId}/PlaybackInfo",
        Need::QueueItem("itemId"),
    ),
    (
        Method::POST,
        "/Items/{itemId}/PlaybackInfo",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/MediaSegments/{itemId}",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Items/{itemId}/Images",
        Need::Picture("itemId"),
    ),
    (
        Method::GET,
        "/Items/{itemId}/Images/{imageType}",
        Need::Picture("itemId"),
    ),
    (
        Method::GET,
        "/Items/{itemId}/Images/{imageType}/{imageIndex}",
        Need::Picture("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/stream",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/stream.{container}",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/master.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/main.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/live.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/{mediaSourceId}/Subtitles/{index}/subtitles.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/Stream.{routeFormat}",
        Need::QueueItem("routeItemId"),
    ),
    (
        Method::GET,
        "/Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/{routeStartPositionTicks}/Stream.{routeFormat}",
        Need::QueueItem("routeItemId"),
    ),
    (
        Method::GET,
        "/Videos/{videoId}/{mediaSourceId}/Attachments/{index}",
        Need::QueueItem("videoId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/Trickplay/{width}/tiles.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Videos/{itemId}/Trickplay/{width}/{index}.jpg",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/stream",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/stream.{container}",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/universal",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/master.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/main.m3u8",
        Need::QueueItem("itemId"),
    ),
    (
        Method::GET,
        "/Audio/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
        Need::QueueItem("itemId"),
    ),
];

/// A rule: what the route needs, and where its parameter is among the
/// mounted path's parameters.
#[derive(Debug, Clone, Copy)]
struct Rule {
    need: Need,
    parameter: Option<usize>,
}

/// [`RULES`] by method and mounted path shape (parameter names left
/// out, as the router mounts rows of one shape under the first row's
/// names).
static RULE_INDEX: LazyLock<HashMap<(Method, String), Rule>> = LazyLock::new(|| {
    let mut index = HashMap::new();
    for (method, path, need) in RULES {
        let mount = ApiRoute::<()>::mount_path_of(path);
        let name = match need {
            Need::Group(name) | Need::QueueItem(name) | Need::Picture(name) => Some(*name),
            Need::Nothing | Need::Control | Need::QueueIds | Need::OwnDevice => None,
        };
        let parameter = name.map(|name| {
            parameter_names(&mount)
                .position(|candidate| candidate == name)
                .expect("a guest rule names a whole-segment parameter of its path")
        });
        let rule = Rule {
            need: *need,
            parameter,
        };
        index.insert((method.clone(), api_router::path_shape(&mount)), rule);
    }
    index
});

/// The parameter names of a mounted path, in order.
fn parameter_names(mount: &str) -> impl Iterator<Item = &str> {
    mount.split('/').filter_map(|segment| {
        segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
    })
}

/// The middleware (a route layer of the API router: the matched path is
/// known).
pub async fn guest_gate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let query = QueryParams::from_query(request.uri().query().unwrap_or_default());
    let legacy = state.config.server().enable_legacy_authorization;
    let credentials = request_credentials(request.headers(), &query, legacy);
    let Some(token) = credentials.token else {
        return next.run(request).await;
    };
    let now = Utc::now();
    let Some(pass) = state
        .sync_play
        .read(|groups| groups.guest(&token, now).cloned())
    else {
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    match admits(&state, &mut parts, &query, &pass).await {
        Ok(true) => next.run(Request::from_parts(parts, body)).await,
        Ok(false) => ApiError::Bare(StatusCode::FORBIDDEN).into_response(),
        Err(error) => error.into_response(),
    }
}

/// Whether the guest of `pass` may make this request.
async fn admits(
    state: &AppState,
    parts: &mut Parts,
    query: &QueryParams,
    pass: &GuestPass,
) -> Result<bool, ApiError> {
    let Some(matched) = parts.extensions.get::<MatchedPath>() else {
        return Ok(false);
    };
    let shape = api_router::path_shape(matched.as_str());
    let method = if parts.method == Method::HEAD {
        Method::GET
    } else {
        parts.method.clone()
    };
    let Some(rule) = RULE_INDEX.get(&(method, shape)).copied() else {
        return Ok(false);
    };
    let parameter = match rule.parameter {
        Some(index) => match RawPathParams::from_request_parts(parts, state).await {
            Ok(params) => params.iter().nth(index).map(|(_, value)| value.to_owned()),
            Err(_) => None,
        },
        None => None,
    };
    let id = parameter
        .as_deref()
        .and_then(|value| Uuid::parse_str(value).ok());
    let queue = || {
        state.sync_play.read(|groups| {
            groups
                .get(pass.group_id)
                .map(foxden_sync_play::Group::item_ids)
                .unwrap_or_default()
        })
    };
    Ok(match rule.need {
        Need::Nothing => true,
        Need::Control => pass.control,
        Need::Group(_) => id == Some(pass.group_id.as_uuid()),
        Need::QueueItem(_) => match id.map(ItemId::from_uuid) {
            Some(id) if queue().contains(&id) && names_no_other_item(query, id) => {
                names_own_source(state, query, id).await?
            }
            _ => false,
        },
        Need::Picture(_) => match id {
            Some(id) => is_queue_picture(state, &queue(), ItemId::from_uuid(id)).await?,
            None => false,
        },
        Need::QueueIds => lists_queue_items(query, &queue()),
        Need::OwnDevice => query.get("deviceId") == Some(pass.device_id.as_str()),
    })
}

/// Whether the request's `itemId`, if any, is `item`: the subtitle
/// stream routes let it replace the path's item, so a queue item in the
/// path would otherwise open another item's subtitles.
fn names_no_other_item(query: &QueryParams, item: ItemId) -> bool {
    match query
        .get("itemId")
        .map(str::trim)
        .filter(|named| !named.is_empty())
    {
        Some(named) => Uuid::parse_str(named).is_ok_and(|named| named == item.as_uuid()),
        None => true,
    }
}

/// Whether the request's `mediaSourceId`, if any, is one of `item`'s own
/// sources (its versions): some routes read that source whatever the
/// path's item (trickplay).
async fn names_own_source(
    state: &AppState,
    query: &QueryParams,
    item: ItemId,
) -> Result<bool, ApiError> {
    let Some(wanted) = query
        .get("mediaSourceId")
        .map(str::trim)
        .filter(|wanted| !wanted.is_empty())
    else {
        return Ok(true);
    };
    let Ok(wanted) = Uuid::parse_str(wanted) else {
        return Ok(false);
    };
    if wanted == item.as_uuid() {
        return Ok(true);
    }
    let items = state.database.items().get_many(&[item]).await?;
    let Some(found) = items.first() else {
        return Ok(false);
    };
    let batch = MediaBatch::load(state, &items, None).await?;
    let sources = playback_info::playback_media_sources(&batch, found, None);
    Ok(sources
        .iter()
        .any(|source| Uuid::parse_str(&source.id).is_ok_and(|id| id == wanted)))
}

/// Whether `id` is an item of `queue` or the album, season or series of
/// one.
async fn is_queue_picture(
    state: &AppState,
    queue: &[ItemId],
    id: ItemId,
) -> Result<bool, ApiError> {
    if queue.contains(&id) {
        return Ok(true);
    }
    for item in state.database.items().get_many(queue).await? {
        let links = &item.links;
        if [links.parent_id, links.season_id, links.series_id].contains(&Some(id)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the request's `Ids`, read as the handler reads them, are
/// items of `queue`. An empty list is refused: the handler then lists
/// everything (repeated keys are taken whole, and a value that does not
/// parse is skipped, so `Ids=a,b&Ids=a,b` is empty there).
fn lists_queue_items(query: &QueryParams, queue: &[ItemId]) -> bool {
    let ids = items_request::guids(query, "ids");
    !ids.is_empty() && ids.iter().all(|id| queue.contains(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_is_a_route() {
        let routes: Vec<(Method, &str)> = api_router::api_routes()
            .chain(api_router::hidden_routes())
            .chain(api_router::foxden_routes())
            .map(|route| (route.method.clone(), route.path))
            .collect();
        for (method, path, _) in RULES {
            assert!(
                routes.contains(&(method.clone(), *path)),
                "{method} {path} is not a route"
            );
        }
        assert_eq!(RULE_INDEX.len(), RULES.len(), "no two rules share a shape");
    }
}
