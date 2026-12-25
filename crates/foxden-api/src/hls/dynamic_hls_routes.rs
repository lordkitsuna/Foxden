//! The routes of `DynamicHlsController` (video and audio HLS), served by
//! the native remuxer until Phase 12 transcodes. ADR 0020: they require a
//! token.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::MediaStreamType;
use foxden_core::TrickplayInfo;
use foxden_core::mime_types;
use foxden_media::EncodingJob;
use foxden_media::HlsVariant;
use foxden_media::MasterPlaylist;
use foxden_media::backend_chain::FallbackPolicy;
use foxden_media::master_playlist::ClientNetwork;
use foxden_media::master_playlist::ExtraEntry;
use foxden_media::master_playlist::ExtraVariant;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::HlsCall;
use crate::dto::stream_display_title;
use crate::dto::stream_display_title::StreamLabels;
use crate::hls::hls_segment;
use crate::hls::hls_transcode;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use crate::playback::stream_routes;
use crate::playback::variant_url;

/// The HLS routes.
pub const DYNAMIC_HLS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/master.m3u8",
        endpoint: |filter| routing::on(filter, video_master),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Videos/{itemId}/master.m3u8",
        endpoint: |filter| routing::on(filter, video_master),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/main.m3u8",
        endpoint: |filter| routing::on(filter, video_variant),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
        endpoint: |filter| routing::on(filter, hls_segment::video_segment),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/live.m3u8",
        endpoint: |filter| routing::on(filter, live_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/master.m3u8",
        endpoint: |filter| routing::on(filter, audio_master),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Audio/{itemId}/master.m3u8",
        endpoint: |filter| routing::on(filter, audio_master),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/main.m3u8",
        endpoint: |filter| routing::on(filter, audio_variant),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
        endpoint: |filter| routing::on(filter, hls_segment::audio_segment),
    },
];

/// `GetMasterHlsVideoPlaylist` and `HeadMasterHlsVideoPlaylist`.
async fn video_master(call: HlsCall) -> Result<Response, ApiError> {
    master_playlist(&call, RequestKind::Video).await
}

/// `GetMasterHlsAudioPlaylist` and `HeadMasterHlsAudioPlaylist`.
async fn audio_master(call: HlsCall) -> Result<Response, ApiError> {
    master_playlist(&call, RequestKind::Audio).await
}

/// `GetVariantHlsVideoPlaylist`.
async fn video_variant(call: HlsCall) -> Result<Response, ApiError> {
    variant_playlist(&call, RequestKind::Video).await
}

/// `GetVariantHlsAudioPlaylist`.
async fn audio_variant(call: HlsCall) -> Result<Response, ApiError> {
    variant_playlist(&call, RequestKind::Audio).await
}

/// `GetLiveHlsStream`: always an ffmpeg event playlist (never with the
/// `Fail` fallback policy).
async fn live_playlist(call: HlsCall) -> Result<Response, ApiError> {
    let job = call.job(RequestKind::Video, HlsAction::Live).await?;
    if call.state.config.transcoding().fallback_policy() == FallbackPolicy::Fail {
        return Err(stream_routes::no_transcoder());
    }
    let variant = HlsVariant {
        job: &job,
        keyframes: None,
        user_agent: call.user_agent(),
    };
    let segment_length = variant.segment_length_seconds();
    let extension = if variant.is_fmp4() { ".mp4" } else { ".ts" };
    let text = hls_transcode::live_playlist(&call, job, segment_length, extension).await?;
    playlist_response(text)
}

/// `DynamicHlsHelper.GetMasterHlsPlaylist`, the same whichever backend
/// will make the segments (one must be able to).
async fn master_playlist(call: &HlsCall, kind: RequestKind) -> Result<Response, ApiError> {
    let job = call.job(kind, HlsAction::Master).await?;
    stream_routes::choose_backend(&call.state, &job)?;
    let titles = subtitle_titles(&call.state, &job);
    // `AddTrickplay` for video (`VideoRequest`) that is not a live
    // stream (a source with a runtime), keyed by the source id.
    let source_id = job.request.media_source_id.as_deref();
    let wanted = kind == RequestKind::Video
        && job.request.enable_trickplay
        && job.media_source.run_time_ticks.is_some();
    let trickplay = match source_id.and_then(|id| Uuid::parse_str(id).ok()) {
        Some(id) if wanted => {
            let item = ItemId::from_uuid(id);
            call.state.database.trickplay().of_items(&[item]).await?
        }
        _ => Vec::new(),
    };
    let network = if call.state.is_in_local_network(call.remote_ip) {
        ClientNetwork::Local
    } else {
        ClientNetwork::Remote
    };
    let extras = ExtraVariant::for_job(&job, call.state.encoder_options(), network);
    let master = MasterCall {
        method: &call.method,
        raw_query: call.raw_query.as_deref(),
        access_token: call.info().token.as_deref().unwrap_or_default(),
        trickplay: &trickplay,
        extras: &extras,
    };
    master_response(&master, &job, &titles)
}

/// What a master playlist answer reads from its request.
pub(crate) struct MasterCall<'a> {
    pub method: &'a Method,
    /// The query as received (without `?`); the variant URL repeats it.
    pub raw_query: Option<&'a str>,
    pub access_token: &'a str,
    /// The source's trickplay sets.
    pub trickplay: &'a [TrickplayInfo],
    /// The entries after the main one.
    pub extras: &'a [ExtraVariant],
}

/// The master playlist of `job` (empty for HEAD), not cached.
///
/// # Errors
/// A header value is not valid (never for the types used).
pub(crate) fn master_response(
    call: &MasterCall<'_>,
    job: &EncodingJob,
    titles: &BTreeMap<i32, String>,
) -> Result<Response, ApiError> {
    let body = if *call.method == Method::HEAD {
        String::new()
    } else {
        let variant_url = variant_url::variant_url(call.raw_query, job);
        let mut extras = Vec::new();
        for variant in call.extras {
            extras.push(ExtraEntry {
                variant: *variant,
                url: variant_url::extra_variant_url(&variant_url, *variant),
            });
        }
        MasterPlaylist {
            job,
            variant_url: &variant_url,
            subtitle_titles: titles,
            access_token: call.access_token,
            trickplay: call.trickplay,
            extras: &extras,
        }
        .to_playlist()
    };
    let mut response = playlist_response(body)?;
    response
        .headers_mut()
        .insert(header::EXPIRES, HeaderValue::from_static("0"));
    Ok(response)
}

/// `GetVariantPlaylistInternal`: the segments, cut at the stored
/// keyframes when the video is copied, else of equal length (for either
/// backend).
async fn variant_playlist(call: &HlsCall, kind: RequestKind) -> Result<Response, ApiError> {
    let job = call.job(kind, HlsAction::Variant).await?;
    stream_routes::choose_backend(&call.state, &job)?;
    let keyframes = call
        .state
        .database
        .items()
        .keyframes_of(job.source_item_id())
        .await?;
    let variant = HlsVariant {
        job: &job,
        keyframes: keyframes.as_ref(),
        user_agent: call.user_agent(),
    };
    let query = call
        .raw_query
        .as_deref()
        .map(|raw| format!("?{raw}"))
        .unwrap_or_default();
    // Jellyfin throws without a segment length or a runtime.
    let text = variant
        .main_playlist(&query)
        .to_playlist()
        .ok_or(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    playlist_response(text)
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
    let value = HeaderValue::from_str(&content_type)
        .map_err(|_| ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    response.headers_mut().insert(header::CONTENT_TYPE, value);
    Ok(response)
}
