//! The progressive stream routes of `VideosController` and
//! `AudioController` (`GetVideoStream`, `GetAudioStream` and their
//! `stream.{container}` forms, GET and HEAD): the file as it is, or a
//! progressive transcode by ffmpeg. ADR 0020: they require a token.

use std::path::Path;

use axum::extract::RawPathParams;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_media::MediaProtocol;

use foxden_media::EncodingJob;
use foxden_media::MediaSource;
use foxden_media::media_backend::BackendKind;
use foxden_media::transcode_manager::TranscodeError;
use foxden_media::transcoding_job::TranscodingJobKind;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::Playback;
use crate::QueryParams;
use crate::StreamRequest;
use crate::UserItemTarget;
use crate::hls::hls_call;
use crate::http::file_response;
use crate::playback::encoding_query;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use crate::playback::media_info_routes;
use crate::playback::progressive_transcode;
use crate::playback::progressive_transcode::ProgressiveCall;
use crate::playback::static_stream;
use crate::playback::static_stream::SourceChoice;
use crate::users::user_checks;

/// The stream routes.
pub const STREAM_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/stream",
        endpoint: |filter| routing::on(filter, video_stream),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Videos/{itemId}/stream",
        endpoint: |filter| routing::on(filter, video_stream),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/stream.{container}",
        endpoint: |filter| routing::on(filter, video_stream),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Videos/{itemId}/stream.{container}",
        endpoint: |filter| routing::on(filter, video_stream),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/stream",
        endpoint: |filter| routing::on(filter, audio_stream),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Audio/{itemId}/stream",
        endpoint: |filter| routing::on(filter, audio_stream),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/stream.{container}",
        endpoint: |filter| routing::on(filter, audio_stream),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Audio/{itemId}/stream.{container}",
        endpoint: |filter| routing::on(filter, audio_stream),
    },
];

/// Which controller answers: video streams statically only on the
/// `static` query flag, audio also on `Params`' static value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Video,
    Audio,
}

/// The request's parts every stream route reads.
struct StreamCall {
    authorized: Authorized<Playback>,
    state: AppState,
    target: UserItemTarget,
    route: RawPathParams,
    params: QueryParams,
    method: Method,
    headers: HeaderMap,
    negotiation: Negotiation,
}

#[expect(clippy::too_many_arguments, reason = "axum extractors")]
async fn video_stream(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    route: RawPathParams,
    params: QueryParams,
    negotiation: Negotiation,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let call = StreamCall {
        authorized,
        state,
        target,
        route,
        params,
        method,
        headers,
        negotiation,
    };
    stream(call, StreamKind::Video).await
}

#[expect(clippy::too_many_arguments, reason = "axum extractors")]
async fn audio_stream(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    route: RawPathParams,
    params: QueryParams,
    negotiation: Negotiation,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let call = StreamCall {
        authorized,
        state,
        target,
        route,
        params,
        method,
        headers,
        negotiation,
    };
    stream(call, StreamKind::Audio).await
}

/// `GetVideoStream`/`AudioHelper.GetAudioStream` for static requests.
async fn stream(call: StreamCall, kind: StreamKind) -> Result<Response, ApiError> {
    let item_id = call.target.item_id.unwrap_or_default();
    let mut route_container: Option<&str> = None;
    for (name, value) in &call.route {
        if name == "container" {
            route_container = Some(value);
        }
    }
    let request = StreamRequest::read(ItemId::from_uuid(item_id), route_container, &call.params)?;
    let info = &call.authorized.auth.info;
    let (_, item) =
        media_info_routes::user_and_item(&call.state, info, None, Some(item_id)).await?;
    let wants_static = match kind {
        StreamKind::Video => request.static_flag,
        StreamKind::Audio => request.is_static,
    };
    if !wants_static {
        return progressive(&call, kind, &item, route_container.map(str::to_owned)).await;
    }
    let http = HttpCall {
        method: &call.method,
        headers: &call.headers,
        negotiation: &call.negotiation,
    };
    send_stream(&call.state, &http, &item, &request, wants_static).await
}

/// `GetVideoStream`/`GetAudioStream` that transcode: the job for the
/// request, served progressively by ffmpeg.
async fn progressive(
    call: &StreamCall,
    kind: StreamKind,
    item: &Item,
    route_container: Option<String>,
) -> Result<Response, ApiError> {
    let item_id = call.target.item_id.unwrap_or_default();
    let request_kind = match kind {
        StreamKind::Video => RequestKind::Video,
        StreamKind::Audio => RequestKind::Audio,
    };
    let mut request = encoding_query::read(
        ItemId::from_uuid(item_id),
        &call.params,
        request_kind,
        HlsAction::Progressive,
    )?;
    if let Some(container) = &route_container {
        request.container = Some(container.clone());
    }
    let info = &call.authorized.auth.info;
    request.user_id = info.user_id;
    hls_call::own_device(&mut request, info);
    let choice = SourceChoice {
        media_source_id: request.media_source_id.as_deref(),
        live_stream_id: request.live_stream_id.as_deref(),
    };
    let mut source = static_stream::source_of(&call.state, item, choice).await?;
    static_stream::for_transcoder(
        &call.state,
        item,
        &mut source,
        &request,
        kind == StreamKind::Video,
    )
    .await?;
    let job = EncodingJob::new(
        request,
        source,
        kind == StreamKind::Video,
        TranscodingJobKind::Progressive,
        route_container.as_deref().unwrap_or_default(),
        hls_call::permissions(info),
        call.state.encoder_options(),
    );
    choose_backend(&call.state, &job)?;
    let container = progressive_transcode::output_container(&job, route_container.as_deref());
    let user_agent = call
        .headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let progressive_call = ProgressiveCall {
        state: &call.state,
        method: &call.method,
        user_agent,
        video: kind == StreamKind::Video,
    };
    progressive_transcode::transcode(progressive_call, &job, &container).await
}

/// The parts of an HTTP request a file answer reads.
pub(crate) struct HttpCall<'a> {
    pub method: &'a Method,
    pub headers: &'a HeaderMap,
    pub negotiation: &'a Negotiation,
}

/// What `GetVideoStream` and `AudioHelper.GetAudioStream` do after
/// `GetStreamingState`: the file as it is when `wants_static`, else a
/// transcode (not before Phase 12).
///
/// # Errors
/// The source is unknown or not a local file, or a transcode is asked.
pub(crate) async fn send_stream(
    state: &AppState,
    http: &HttpCall<'_>,
    item: &Item,
    request: &StreamRequest,
    wants_static: bool,
) -> Result<Response, ApiError> {
    let choice = SourceChoice {
        media_source_id: request.media_source_id.as_deref(),
        live_stream_id: request.live_stream_id.as_deref(),
    };
    let source = static_stream::file_source_of(state, item, choice).await?;
    if !wants_static {
        return Err(no_transcoder());
    }
    send_source(http, request, &source).await
}

/// `send_stream` once the source is known: a remote one redirected to,
/// a local file sent with ranges.
///
/// # Errors
/// The source is not a file the server can send, or it is missing.
pub(crate) async fn send_source(
    http: &HttpCall<'_>,
    request: &StreamRequest,
    source: &MediaSource,
) -> Result<Response, ApiError> {
    if source.is_remote
        && let Some(address) = source.path.as_deref()
    {
        // Jellyfin proxies remote sources; a redirect costs nothing here
        // (a rustpiped playlist needs no key).
        return Ok(Redirect::temporary(address).into_response());
    }
    if source.protocol != MediaProtocol::File {
        // Jellyfin proxies static HTTP sources; other ones are not
        // proxied yet.
        let protocol = source.protocol.as_str();
        let text = format!("Input protocol {protocol} cannot be streamed statically");
        return user_checks::status_text(http.negotiation, StatusCode::BAD_REQUEST, &text);
    }
    // Jellyfin transcodes DVD and Blu-ray folders even when asked for
    // the file; library sources are always plain video files.
    let path = source.path.as_deref().unwrap_or_default();
    let container = static_stream::output_container(request, source);
    let content_type = static_stream::content_type(&container, path);
    let path = Path::new(path);
    file_response::physical_file(http.method, http.headers, path, &content_type, None).await
}

/// The backend that serves `job` (docs/architecture.md section 1): each decline is logged
/// at debug; with none (the `Fail` policy, or no ffmpeg binary) the job is
/// refused as Jellyfin answers an ffmpeg that cannot start.
///
/// # Errors
/// No backend takes the job (500).
pub(crate) fn choose_backend(state: &AppState, job: &EncodingJob) -> Result<BackendKind, ApiError> {
    let selection = state.backends().select(job);
    for decline in &selection.declines {
        tracing::debug!(backend = %decline.backend, reason = %decline.reason, "backend declined");
    }
    match selection.chosen {
        Some(backend) => Ok(backend),
        None => {
            let reasons: Vec<String> = selection
                .declines
                .iter()
                .map(|decline| format!("{}: {}", decline.backend, decline.reason))
                .collect();
            tracing::warn!(reasons = %reasons.join("; "), "no media backend can serve the job");
            Err(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))
        }
    }
}

/// A request Jellyfin would transcode: no transcoder before Phase 12,
/// answered as Jellyfin answers an ffmpeg that cannot start.
pub(crate) fn no_transcoder() -> ApiError {
    tracing::warn!("a stream asked for transcoding, which is not available yet");
    ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR)
}

/// The answer for an ffmpeg job that did not start: 429 when the server
/// runs its most ffmpeg jobs (as a user past their stream limit gets),
/// else Jellyfin's 500.
pub(crate) fn start_error(error: TranscodeError) -> ApiError {
    if let TranscodeError::Busy { limit } = error {
        tracing::info!(limit, "refused an ffmpeg job past the server's limit");
        return ApiError::Exception(StatusCode::TOO_MANY_REQUESTS);
    }
    tracing::error!("{error}");
    ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR)
}
