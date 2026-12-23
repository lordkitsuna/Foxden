//! `MediaInfoController` (`Jellyfin.Api/Controllers/MediaInfoController.cs`):
//! playback info, live streams and the bitrate test.
//!
//! Library files never need opening, so no live stream is ever open:
//! opening one answers 404 (Jellyfin fails on the unknown provider),
//! closing one does nothing.

use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_auth::AuthorizationInfo;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::PlaybackErrorCode;
use foxden_model::generated::objects::DeviceProfile;
use foxden_model::generated::objects::OpenLiveStreamDto;
use foxden_model::generated::objects::PlaybackInfoDto;
use foxden_model::generated::objects::PlaybackInfoResponse;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::Playback;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::dto::device_profile_dto;
use crate::items::item_list;
use crate::playback::device_override::DeviceOverride;
use crate::playback::playback_info;
use crate::playback::playback_info::Caller;
use crate::playback::playback_info::PlaybackRequest;
use crate::playback::safe_retry;
use crate::playback::safe_retry::LearnedLimits;
use crate::playback::stream_limit;
use crate::rustpiped::remote_playback::VariantLimits;
use crate::users::user_checks;

/// The media info routes.
pub const MEDIA_INFO_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/PlaybackInfo",
        endpoint: |filter| routing::on(filter, get_playback_info),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/PlaybackInfo",
        endpoint: |filter| routing::on(filter, post_playback_info),
    },
    ApiRoute {
        method: Method::POST,
        path: "/LiveStreams/Open",
        endpoint: |filter| routing::on(filter, open_live_stream),
    },
    ApiRoute {
        method: Method::POST,
        path: "/LiveStreams/Close",
        endpoint: |filter| routing::on(filter, close_live_stream),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Playback/BitrateTest",
        endpoint: |filter| routing::on(filter, bitrate_test),
    },
];

/// The requested user (`RequestHelpers.GetUserId`; none for an API key
/// naming none) and the item they may see.
pub(crate) async fn user_and_item(
    state: &AppState,
    principal: &AuthorizationInfo,
    requested_user: Option<Uuid>,
    item_id: Option<Uuid>,
) -> Result<(Option<UserDetails>, Item), ApiError> {
    let user_id = user_checks::request_user_id(principal, requested_user)?;
    let user = if user_id.is_nil() {
        None
    } else {
        user_checks::find_user(state, user_id).await?
    };
    let id = ItemId::from_uuid(item_id.unwrap_or_default());
    let item = match &user {
        Some(user) => item_list::visible_item(state, user, id).await?,
        None => item_list::item(state, id).await?,
    };
    let item = item.ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    Ok((user, item))
}

/// `GET /Items/{itemId}/PlaybackInfo` (`GetPlaybackInfo`): the sources
/// without a device decision.
async fn get_playback_info(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let (user, item) = user_and_item(
        &state,
        &authorized.auth.info,
        target.user_id,
        target.item_id,
    )
    .await?;
    let limits = VariantLimits::default();
    let (response, _) =
        playback_info::playback_info(&state, &item, user.as_ref(), None, limits).await?;
    negotiation.json(&response)
}

/// `POST /Items/{itemId}/PlaybackInfo` (`GetPostedPlaybackInfo`): with a
/// device profile (the body's, else the device's reported one), each
/// source carries the decision for it. Query values win over the body's.
async fn post_playback_info(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    origin: ClientOrigin,
    params: QueryParams,
    negotiation: Negotiation,
    body: Result<Option<JsonBody<PlaybackInfoDto>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let body = body
        .map_err(|rejection| rejection.for_parameter("playbackInfoDto"))?
        .map(|JsonBody(body)| body)
        .unwrap_or_default();
    let query = PostedQuery::read(&params)?;
    let info = &*authorized.auth.info;
    let profile = posted_profile(&state, info, &body);
    let requested_user = target.user_id.or(body.user_id.map(JfGuid::into_uuid));
    let (user, item) = user_and_item(
        &state,
        &authorized.auth.info,
        requested_user,
        target.item_id,
    )
    .await?;
    let media_source_id = query
        .media_source_id
        .clone()
        .or_else(|| body.media_source_id.clone());
    let live_stream_id = query.live_stream_id.as_deref();
    no_live_stream(live_stream_id.or(body.live_stream_id.as_deref()))?;
    let request = query.merge(&body, media_source_id.as_deref());
    let is_local = state.is_in_local_network(origin.remote_ip);
    let media_profile = profile.as_ref().map(device_profile_dto::to_media_profile);
    let limits = playback_info::variant_limits(
        &state,
        request.max_streaming_bitrate,
        media_profile.as_ref(),
        user.as_ref(),
        is_local,
    );
    let (mut response, sources) = playback_info::playback_info(
        &state,
        &item,
        user.as_ref(),
        media_source_id.as_deref(),
        limits,
    )
    .await?;
    let Some(profile) = media_profile.filter(|_| response.error_code.is_none()) else {
        return negotiation.json(&response);
    };
    // `SetDeviceSpecificData` needs the user (404 without one).
    let user = user.ok_or(ApiError::Exception(StatusCode::NOT_FOUND))?;
    let device_id = info.device_id.as_deref();
    if !request.enable_direct_play || !request.enable_direct_stream {
        // A client's fallback after a failure (ADR 0019 safe retry).
        safe_retry::learn_from_retry(&state, device_id, item.id.as_uuid()).await?;
    }
    let learned = LearnedLimits::for_device(&state, device_id).await?;
    let overrides = DeviceOverride::for_device(&state, device_id).await?;
    let caller = Caller {
        device_id,
        token: info.token.as_deref(),
        is_local,
        stereo_downmix: playback_info::wants_stereo_downmix(&state, user.id, device_id).await?,
        learned: &learned,
        overrides: overrides.as_ref(),
        client: info.client.as_deref(),
    };
    playback_info::decide_sources(
        &state,
        &item,
        &mut response,
        sources,
        &profile,
        &user,
        &request,
        &caller,
        &|_| {},
    )
    .await?;
    playback_info::sort_media_sources(&mut response, request.max_streaming_bitrate);
    let needs_the_server = !response.media_sources.is_empty()
        && response
            .media_sources
            .iter()
            .all(|source| !source.supports_direct_play && !source.supports_direct_stream);
    let play_session_id = response.play_session_id.as_deref().unwrap_or_default();
    if needs_the_server && stream_limit::is_at_limit(&state, user.id, play_session_id) {
        // The user's stream limit (`/foxden/Streaming/Settings`): clients
        // show this code as too many streams.
        response = PlaybackInfoResponse {
            error_code: Some(PlaybackErrorCode::RateLimitExceeded),
            ..PlaybackInfoResponse::default()
        };
    }
    negotiation.json(&response)
}

/// The body's device profile, else the one the device reported.
fn posted_profile(
    state: &AppState,
    info: &AuthorizationInfo,
    body: &PlaybackInfoDto,
) -> Option<DeviceProfile> {
    if let Some(profile) = &body.device_profile {
        return Some(profile.clone());
    }
    let device = info.device_id.as_deref()?;
    state.sessions.device_profile(device)
}

/// No live stream is ever open: a non-blank id is a 404 (Jellyfin fails
/// on the unknown id with a 500).
fn no_live_stream(live_stream_id: Option<&str>) -> Result<(), ApiError> {
    if live_stream_id.is_some_and(|id| !id.trim().is_empty()) {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    Ok(())
}

/// The obsolete query parameters of `GetPostedPlaybackInfo`.
struct PostedQuery {
    max_streaming_bitrate: Option<i32>,
    start_time_ticks: Option<i64>,
    audio_stream_index: Option<i32>,
    subtitle_stream_index: Option<i32>,
    max_audio_channels: Option<i32>,
    media_source_id: Option<String>,
    live_stream_id: Option<String>,
    enable_direct_play: Option<bool>,
    enable_direct_stream: Option<bool>,
    enable_transcoding: Option<bool>,
    allow_video_stream_copy: Option<bool>,
    allow_audio_stream_copy: Option<bool>,
}

impl PostedQuery {
    fn read(params: &QueryParams) -> Result<Self, ApiError> {
        params.optional_bool("autoOpenLiveStream")?;
        Ok(Self {
            max_streaming_bitrate: params.optional("maxStreamingBitrate")?,
            start_time_ticks: params.optional("startTimeTicks")?,
            audio_stream_index: params.optional("audioStreamIndex")?,
            subtitle_stream_index: params.optional("subtitleStreamIndex")?,
            max_audio_channels: params.optional("maxAudioChannels")?,
            media_source_id: params.get("mediaSourceId").map(str::to_owned),
            live_stream_id: params.get("liveStreamId").map(str::to_owned),
            enable_direct_play: params.optional_bool("enableDirectPlay")?,
            enable_direct_stream: params.optional_bool("enableDirectStream")?,
            enable_transcoding: params.optional_bool("enableTranscoding")?,
            allow_video_stream_copy: params.optional_bool("allowVideoStreamCopy")?,
            allow_audio_stream_copy: params.optional_bool("allowAudioStreamCopy")?,
        })
    }

    /// Query values, else the body's, else Jellyfin's defaults.
    fn merge<'a>(
        &self,
        body: &PlaybackInfoDto,
        media_source_id: Option<&'a str>,
    ) -> PlaybackRequest<'a> {
        let defaults = PlaybackRequest::default();
        let flag = |query: Option<bool>, body: Option<bool>, default: bool| {
            query.or(body).unwrap_or(default)
        };
        PlaybackRequest {
            media_source_id,
            max_streaming_bitrate: self.max_streaming_bitrate.or(body.max_streaming_bitrate),
            start_time_ticks: self.start_time_ticks.or(body.start_time_ticks).unwrap_or(0),
            audio_stream_index: self.audio_stream_index.or(body.audio_stream_index),
            subtitle_stream_index: self.subtitle_stream_index.or(body.subtitle_stream_index),
            max_audio_channels: self.max_audio_channels.or(body.max_audio_channels),
            enable_direct_play: flag(
                self.enable_direct_play,
                body.enable_direct_play,
                defaults.enable_direct_play,
            ),
            enable_direct_stream: flag(
                self.enable_direct_stream,
                body.enable_direct_stream,
                defaults.enable_direct_stream,
            ),
            enable_transcoding: flag(
                self.enable_transcoding,
                body.enable_transcoding,
                defaults.enable_transcoding,
            ),
            allow_video_stream_copy: flag(
                self.allow_video_stream_copy,
                body.allow_video_stream_copy,
                true,
            ),
            allow_audio_stream_copy: flag(
                self.allow_audio_stream_copy,
                body.allow_audio_stream_copy,
                true,
            ),
            always_burn_in_subtitle_when_transcoding: body
                .always_burn_in_subtitle_when_transcoding
                .unwrap_or(false),
        }
    }
}

/// `POST /LiveStreams/Open` (`OpenLiveStream`): no source needs opening,
/// so every open token is unknown (404); a missing one is a 400, as
/// Jellyfin's `ArgumentException`.
async fn open_live_stream(
    _: Authorized<DefaultPolicy>,
    params: QueryParams,
    body: Result<Option<JsonBody<OpenLiveStreamDto>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let body = body
        .map_err(|rejection| rejection.for_parameter("openLiveStreamDto"))?
        .map(|JsonBody(body)| body)
        .unwrap_or_default();
    let token = params
        .get("openToken")
        .map(str::to_owned)
        .or(body.open_token);
    if token.is_none_or(|token| token.is_empty()) {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    Err(ApiError::Exception(StatusCode::NOT_FOUND))
}

/// `POST /LiveStreams/Close?liveStreamId=` (`CloseLiveStream`): nothing to
/// close; the id is required.
async fn close_live_stream(
    _: Authorized<DefaultPolicy>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    params.required("liveStreamId")?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /Playback/BitrateTest?size=` (`GetBitrateTestBytes`): `size`
/// random bytes (1 to 100,000,000; 102,400 by default). Jellyfin sends
/// its whole pooled buffer, often larger; exactly `size` here.
async fn bitrate_test(
    _: Authorized<DefaultPolicy>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let size: i32 = params.optional("size")?.unwrap_or(102_400);
    if !(1..=100_000_000).contains(&size) {
        let message = "The requested size must be greater than or equal to 1 and less than or equal to 100000000";
        return Err(ApiError::Validation(vec![(
            "size".to_owned(),
            vec![message.to_owned()],
        )]));
    }
    let mut bytes = vec![0_u8; usize::try_from(size).unwrap_or_default()];
    getrandom::fill(&mut bytes).map_err(|error| ApiError::Internal(error.to_string()))?;
    let mut response = bytes.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    Ok(response)
}
