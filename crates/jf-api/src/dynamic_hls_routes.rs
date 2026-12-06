//! The HLS routes of `DynamicHlsController`, served by the native remuxer
//! until Phase 12 transcodes. ADR 0020: they require a token.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use axum::routing::on;
use jf_auth::AuthorizationInfo;
use jf_core::ItemId;
use jf_core::MediaStreamType;
use jf_core::PermissionKind;
use jf_core::mime_types;
use jf_media::EncodingJob;
use jf_media::HlsVariant;
use jf_media::MasterPlaylist;
use jf_media::RemuxSource;
use jf_media::encoding_job::EncoderOptions;
use jf_media::encoding_job::TranscodePermissions;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::encoding_query;
use crate::hls_segment;
use crate::media_info_routes;
use crate::static_stream;
use crate::static_stream::SourceChoice;
use crate::stream_display_title;
use crate::stream_display_title::StreamLabels;
use crate::stream_routes;
use crate::variant_url;

/// The HLS routes.
pub const DYNAMIC_HLS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/master.m3u8",
        endpoint: |filter| on(filter, master_playlist),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Videos/{itemId}/master.m3u8",
        endpoint: |filter| on(filter, master_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/main.m3u8",
        endpoint: |filter| on(filter, variant_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
        endpoint: |filter| on(filter, hls_segment::video_segment),
    },
];

/// `GetMasterHlsVideoPlaylist` and `HeadMasterHlsVideoPlaylist`.
async fn master_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    params: QueryParams,
    RawQuery(raw_query): RawQuery,
    method: Method,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let job = video_job(&state, info, target, &params, &["mediaSourceId"]).await?;
    if !RemuxSource::serves(&job) {
        return Err(stream_routes::no_transcoder());
    }
    let body = if method == Method::HEAD {
        String::new()
    } else {
        let titles = subtitle_titles(&state, &job);
        let variant_url = variant_url::variant_url(raw_query.as_deref(), &job);
        MasterPlaylist {
            job: &job,
            variant_url: &variant_url,
            subtitle_titles: &titles,
            access_token: info.token.as_deref().unwrap_or_default(),
        }
        .to_playlist()
    };
    let mut response = playlist_response(body)?;
    response
        .headers_mut()
        .insert(header::EXPIRES, HeaderValue::from_static("0"));
    Ok(response)
}

/// `GetVariantHlsVideoPlaylist`: the segments of a remux, cut at the
/// stored keyframes when the video is copied.
async fn variant_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    params: QueryParams,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let job = video_job(&state, info, target, &params, &[]).await?;
    if !RemuxSource::serves(&job) {
        return Err(stream_routes::no_transcoder());
    }
    let keyframes = state
        .database
        .items()
        .keyframes_of(job.request.item_id)
        .await?;
    let variant = HlsVariant {
        job: &job,
        keyframes: keyframes.as_ref(),
        user_agent: user_agent(&headers),
    };
    let query = raw_query.map(|raw| format!("?{raw}")).unwrap_or_default();
    // Jellyfin throws without a segment length or a runtime.
    let text = variant
        .main_playlist(&query)
        .to_playlist()
        .ok_or(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    playlist_response(text)
}

/// The request's `User-Agent`, empty when absent or not text.
pub(crate) fn user_agent(headers: &HeaderMap) -> &str {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// `StreamingHelpers.GetStreamingState` for a video HLS request: the
/// request (`required` lists its `[Required]` query parameters), the
/// item the caller may see, its source and the job.
///
/// # Errors
/// An invalid request (400), an unknown item or source (404), a source
/// list that is empty (400).
pub(crate) async fn video_job(
    state: &AppState,
    info: &AuthorizationInfo,
    target: UserItemTarget,
    params: &QueryParams,
    required: &[&str],
) -> Result<EncodingJob, ApiError> {
    let item_id = target.item_id.unwrap_or_default();
    let request = encoding_query::read_video(ItemId::from_uuid(item_id), params, required)?;
    let (_, item) = media_info_routes::user_and_item(state, info, None, Some(item_id)).await?;
    let choice = SourceChoice {
        media_source_id: request.media_source_id.as_deref(),
        live_stream_id: request.live_stream_id.as_deref(),
    };
    let source = static_stream::source_of(state, &item, choice).await?;
    let is_video_request = true;
    Ok(EncodingJob::new(
        request,
        source,
        is_video_request,
        "m3u8",
        permissions(info),
        EncoderOptions::default(),
    ))
}

/// `TryStreamCopy`: a user without transcoding rights gets copies
/// whatever the client supports; API keys have no user to limit.
fn permissions(info: &AuthorizationInfo) -> TranscodePermissions {
    let may = |kind| {
        info.user
            .as_ref()
            .is_none_or(|user| user.has_permission(kind))
    };
    TranscodePermissions {
        video: may(PermissionKind::EnableVideoPlaybackTranscoding),
        audio: may(PermissionKind::EnableAudioPlaybackTranscoding),
    }
}

/// The display titles of the source's subtitle streams, in the server's
/// UI culture.
fn subtitle_titles(state: &AppState, job: &EncodingJob) -> BTreeMap<i32, String> {
    let culture = state.config.server().ui_culture.clone();
    let labels = StreamLabels::for_stream(MediaStreamType::Subtitle, &culture);
    let mut titles = BTreeMap::new();
    for stream in &job.media_source.streams {
        if stream.kind != MediaStreamType::Subtitle {
            continue;
        }
        if let Some(title) = stream_display_title::display_title(stream, &labels) {
            titles.insert(stream.index, title);
        }
    }
    titles
}

/// A playlist answer with Jellyfin's m3u8 type.
fn playlist_response(body: String) -> Result<Response, ApiError> {
    let content_type = mime_types::mime_type_or_octet_stream("playlist.m3u8");
    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    let value = HeaderValue::from_str(&content_type)
        .map_err(|_| ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    headers.insert(header::CONTENT_TYPE, value);
    Ok(response)
}
