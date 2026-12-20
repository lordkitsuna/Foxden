//! `HlsCall`: the parts of a request every HLS action reads, and
//! `StreamingHelpers.GetStreamingState` over them (`HlsCall::job`).

use std::net::IpAddr;

use axum::extract::FromRequestParts;
use axum::extract::RawPathParams;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::http::request::Parts;
use foxden_auth::AuthorizationInfo;
use foxden_core::ItemId;
use foxden_core::PermissionKind;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::encoding_request;

use crate::ApiError;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::playback::encoding_query;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use crate::playback::media_info_routes;
use crate::playback::static_stream;
use crate::playback::static_stream::SourceChoice;
use foxden_media::transcoding_job::TranscodingJobKind;

/// An authorized HLS request.
pub struct HlsCall {
    pub authorized: Authorized<DefaultPolicy>,
    pub state: AppState,
    pub target: UserItemTarget,
    pub params: QueryParams,
    /// The query string as received, without `?`.
    pub raw_query: Option<String>,
    pub method: Method,
    pub headers: HeaderMap,
    /// The route's parameters by name.
    pub route: Vec<RouteValue>,
    /// The client's address (`GetNormalizedRemoteIP`).
    pub remote_ip: IpAddr,
}

/// One route parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteValue {
    pub name: String,
    pub value: String,
}

impl FromRequestParts<AppState> for HlsCall {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let authorized = Authorized::<DefaultPolicy>::from_request_parts(parts, state).await?;
        let target = UserItemTarget::from_request_parts(parts, state).await?;
        let raw = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::Status(StatusCode::NOT_FOUND))?;
        let mut route = Vec::new();
        for (name, value) in &raw {
            route.push(RouteValue {
                name: name.to_owned(),
                value: value.to_owned(),
            });
        }
        let raw_query = parts.uri.query().map(str::to_owned);
        let origin = parts
            .extensions
            .get::<ClientOrigin>()
            .cloned()
            .unwrap_or_else(ClientOrigin::unknown);
        Ok(Self {
            authorized,
            state: state.clone(),
            target,
            params: QueryParams::from_query(raw_query.as_deref().unwrap_or_default()),
            raw_query,
            method: parts.method.clone(),
            headers: parts.headers.clone(),
            route,
            remote_ip: origin.remote_ip,
        })
    }
}

impl HlsCall {
    /// The caller.
    #[must_use]
    pub fn info(&self) -> &AuthorizationInfo {
        &self.authorized.auth.info
    }

    /// The route parameter `name`.
    #[must_use]
    pub fn route_value(&self, name: &str) -> Option<&str> {
        self.route
            .iter()
            .find(|value| value.name == name)
            .map(|value| value.value.as_str())
    }

    /// The request's `User-Agent`, empty when absent or not text.
    #[must_use]
    pub fn user_agent(&self) -> &str {
        self.headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    /// `StreamingHelpers.GetStreamingState` for a `kind` request to
    /// `action`: the request, the item the caller may see, its source and
    /// the job.
    ///
    /// # Errors
    /// An invalid request (400), an unknown item or source (404), a source
    /// list that is empty (400).
    pub async fn job(&self, kind: RequestKind, action: HlsAction) -> Result<EncodingJob, ApiError> {
        let item_id = self.target.item_id.unwrap_or_default();
        let mut request =
            encoding_query::read(ItemId::from_uuid(item_id), &self.params, kind, action)?;
        let info = self.info();
        request.user_id = info.user_id;
        let (_, item) =
            media_info_routes::user_and_item(&self.state, info, None, Some(item_id)).await?;
        let choice = SourceChoice {
            media_source_id: request.media_source_id.as_deref(),
            live_stream_id: request.live_stream_id.as_deref(),
        };
        let mut source = static_stream::source_of(&self.state, &item, choice).await?;
        static_stream::for_transcoder(&self.state, &item, &mut source, &request).await?;
        let encoders = self.state.encoder_options();
        let build = |request: EncodingRequest| {
            EncodingJob::new(
                request,
                source.clone(),
                kind == RequestKind::Video,
                TranscodingJobKind::Hls,
                "m3u8",
                permissions(info),
                encoders,
            )
        };
        let job = build(request.clone());
        Ok(self.state.backends().prefer_gpu(job, encoders, |codec| {
            let mut request = request.clone();
            request.video_codec = request
                .video_codec
                .as_deref()
                .map(|codecs| encoding_request::with_first(codecs, codec));
            build(request)
        }))
    }
}

/// `TryStreamCopy`: a user without transcoding rights gets copies
/// whatever the client supports; API keys have no user to limit.
pub(crate) fn permissions(info: &AuthorizationInfo) -> TranscodePermissions {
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
