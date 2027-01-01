//! `HlsCall`: the parts of a request every HLS action reads, and
//! `StreamingHelpers.GetStreamingState` over them (`HlsCall::job`).

use std::net::IpAddr;
use std::time::Instant;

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
use crate::Playback;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::hls::hls_sources::HlsSource;
use crate::hls::hls_sources::HlsSourceKey;
use crate::playback::encoding_query;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use crate::playback::media_info_routes;
use crate::playback::static_stream;
use crate::playback::static_stream::SourceChoice;
use crate::users::user_checks;
use foxden_media::transcoding_job::TranscodingJobKind;

/// An authorized HLS request.
pub struct HlsCall {
    pub authorized: Authorized<Playback>,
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
        let authorized = Authorized::<Playback>::from_request_parts(parts, state).await?;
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
        own_device(&mut request, info);
        let HlsSource { item, mut source } = self.source(&request).await?;
        static_stream::for_transcoder(
            &self.state,
            &item,
            &mut source,
            &request,
            kind == RequestKind::Video,
        )
        .await?;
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

    /// The item and source `request` plays: those a request of the same
    /// user for the same source loaded in the last seconds
    /// (`HlsSources`), else loaded, the caller's access checked.
    async fn source(&self, request: &EncodingRequest) -> Result<HlsSource, ApiError> {
        let item_id = self.target.item_id.unwrap_or_default();
        let info = self.info();
        let has_live_stream = request
            .live_stream_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        let key = HlsSourceKey {
            user_id: info.user_id,
            item_id,
            media_source_id: request.media_source_id.clone(),
        };
        let sources = &self.state.media.hls_sources;
        if !has_live_stream && let Some(found) = sources.get(&key, Instant::now()) {
            return Ok(found);
        }
        let started = sources.generation();
        let (_, item) =
            media_info_routes::user_and_item(&self.state, info, None, Some(item_id)).await?;
        let choice = SourceChoice {
            media_source_id: request.media_source_id.as_deref(),
            live_stream_id: request.live_stream_id.as_deref(),
        };
        let source = static_stream::source_of(&self.state, &item, choice).await?;
        let found = HlsSource { item, source };
        sources.insert(key, found.clone(), Instant::now(), started);
        Ok(found)
    }
}

/// Gives `request` the caller's own device unless the caller is an
/// administrator (or an API key): the device names the jobs a seek's
/// restart stops, so a `deviceId` naming another device would stop that
/// device's transcodes (`DELETE /Videos/ActiveEncodings` checks the same).
pub(crate) fn own_device(request: &mut EncodingRequest, info: &AuthorizationInfo) {
    if user_checks::is_admin(info) {
        return;
    }
    if let Some(own) = &info.device_id {
        let named = request.device_id.as_deref();
        if !named.is_some_and(|named| named.eq_ignore_ascii_case(own)) {
            request.device_id = Some(own.clone());
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_carry_the_callers_own_device() {
        let caller = AuthorizationInfo {
            device_id: Some("mine".to_owned()),
            is_authenticated: true,
            ..AuthorizationInfo::default()
        };
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::nil()));
        request.device_id = Some("someone-else".to_owned());
        own_device(&mut request, &caller);
        assert_eq!(request.device_id.as_deref(), Some("mine"), "replaced");
        request.device_id = Some("MINE".to_owned());
        own_device(&mut request, &caller);
        assert_eq!(
            request.device_id.as_deref(),
            Some("MINE"),
            "its own, any case"
        );
        let key = AuthorizationInfo {
            is_api_key: true,
            ..caller
        };
        request.device_id = Some("someone-else".to_owned());
        own_device(&mut request, &key);
        assert_eq!(
            request.device_id.as_deref(),
            Some("someone-else"),
            "administrators name any device"
        );
    }
}
