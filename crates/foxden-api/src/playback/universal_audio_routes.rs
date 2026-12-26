//! `UniversalAudioController`: `/Audio/{itemId}/universal` decides with a
//! device profile built from the query and sends the file as it is when
//! it plays directly, else an HLS master playlist or a progressive
//! transcode (`universal_transcode`). ADR 0020 does not change it:
//! Jellyfin already requires a token.

use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_db::UserDetails;
use foxden_media::MediaSource;
use foxden_model::generated::enums::CodecType;
use foxden_model::generated::enums::DlnaProfileType;
use foxden_model::generated::enums::MediaStreamProtocol;
use foxden_model::generated::enums::ProfileConditionType;
use foxden_model::generated::enums::ProfileConditionValue;
use foxden_model::generated::objects::CodecProfile;
use foxden_model::generated::objects::DeviceProfile;
use foxden_model::generated::objects::DirectPlayProfile;
use foxden_model::generated::objects::MediaSourceInfo;
use foxden_model::generated::objects::PlaybackInfoResponse;
use foxden_model::generated::objects::ProfileCondition;
use foxden_model::generated::objects::TranscodingProfile;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::Negotiation;
use crate::Playback;
use crate::QueryParams;
use crate::StreamRequest;
use crate::UserItemTarget;
use crate::dto::device_profile_dto;
use crate::playback::device_override::DeviceOverride;
use crate::playback::media_info_routes;
use crate::playback::playback_info;
use crate::playback::playback_info::Caller;
use crate::playback::playback_info::DecisionContext;
use crate::playback::playback_info::PlaybackRequest;
use crate::playback::safe_retry::LearnedLimits;
use crate::playback::static_stream;
use crate::playback::stream_request;
use crate::playback::stream_routes;
use crate::playback::stream_routes::HttpCall;
use crate::playback::universal_transcode;
use crate::playback::universal_transcode::UniversalAsk;
use crate::playback::universal_transcode::UniversalHttp;
use crate::playback::universal_transcode::UniversalSource;
use crate::rustpiped::remote_playback::VariantLimits;

/// The universal audio routes.
pub const UNIVERSAL_AUDIO_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/universal",
        endpoint: |filter| routing::on(filter, universal_audio),
    },
    ApiRoute {
        method: Method::HEAD,
        path: "/Audio/{itemId}/universal",
        endpoint: |filter| routing::on(filter, universal_audio),
    },
];

/// The query of `GetUniversalAudioStream`.
#[derive(Debug, Default)]
struct UniversalQuery {
    containers: Vec<String>,
    media_source_id: Option<String>,
    device_id: Option<String>,
    audio_codec: Option<String>,
    max_audio_channels: Option<i32>,
    transcoding_audio_channels: Option<i32>,
    max_streaming_bitrate: Option<i32>,
    start_time_ticks: Option<i64>,
    transcoding_container: Option<String>,
    transcoding_protocol: Option<MediaStreamProtocol>,
    max_audio_sample_rate: Option<i32>,
    max_audio_bit_depth: Option<i32>,
    break_on_non_key_frames: bool,
    audio_bit_rate: Option<i32>,
    enable_audio_vbr_encoding: bool,
}

impl UniversalQuery {
    fn read(params: &QueryParams) -> Result<Self, ApiError> {
        let audio_codec = params.get("audioCodec");
        stream_request::check_container("audioCodec", audio_codec)?;
        let transcoding_container = params.get("transcodingContainer");
        stream_request::check_container("transcodingContainer", transcoding_container)?;
        // Read for validation only (no remote sources yet).
        for name in ["enableRemoteMedia", "enableRedirection"] {
            params.optional_bool(name)?;
        }
        Ok(Self {
            containers: params.comma_list::<String>("container"),
            media_source_id: params.get("mediaSourceId").map(str::to_owned),
            device_id: params.get("deviceId").map(str::to_owned),
            audio_codec: audio_codec.map(str::to_owned),
            max_audio_channels: params.optional("maxAudioChannels")?,
            transcoding_audio_channels: params.optional("transcodingAudioChannels")?,
            max_streaming_bitrate: params.optional("maxStreamingBitrate")?,
            start_time_ticks: params.optional("startTimeTicks")?,
            transcoding_container: transcoding_container.map(str::to_owned),
            transcoding_protocol: params.optional("transcodingProtocol")?,
            max_audio_sample_rate: params.optional("maxAudioSampleRate")?,
            max_audio_bit_depth: params.optional("maxAudioBitDepth")?,
            break_on_non_key_frames: params
                .optional_bool("breakOnNonKeyFrames")?
                .unwrap_or(false),
            audio_bit_rate: params.optional("audioBitRate")?,
            enable_audio_vbr_encoding: params
                .optional_bool("enableAudioVbrEncoding")?
                .unwrap_or(true),
        })
    }

    /// What a transcode reads of the query.
    fn ask(&self) -> UniversalAsk {
        UniversalAsk {
            media_source_id: self.media_source_id.clone(),
            device_id: self.device_id.clone(),
            audio_codec: self.audio_codec.clone(),
            max_audio_channels: self.max_audio_channels,
            max_streaming_bitrate: self.max_streaming_bitrate,
            audio_bit_rate: self.audio_bit_rate,
            start_time_ticks: self.start_time_ticks,
            transcoding_container: self.transcoding_container.clone(),
            max_audio_sample_rate: self.max_audio_sample_rate,
            max_audio_bit_depth: self.max_audio_bit_depth,
            break_on_non_key_frames: self.break_on_non_key_frames,
            enable_audio_vbr_encoding: self.enable_audio_vbr_encoding,
        }
    }

    /// `GetDeviceProfile`: each container (`mp3`, or `mka|opus|vorbis`
    /// with its codecs) plays directly; the transcoding target is the
    /// asked container and codec, else mp3; the limits become one audio
    /// codec profile.
    fn device_profile(&self) -> DeviceProfile {
        DeviceProfile {
            direct_play_profiles: self.direct_play_profiles(),
            transcoding_profiles: vec![self.transcoding_profile()],
            codec_profiles: self.codec_profiles(),
            // `new DeviceProfile()`'s limits.
            max_streaming_bitrate: Some(8_000_000),
            max_static_bitrate: Some(8_000_000),
            music_streaming_transcoding_bitrate: Some(128_000),
            ..DeviceProfile::default()
        }
    }

    fn direct_play_profiles(&self) -> Vec<DirectPlayProfile> {
        let mut direct_play_profiles = Vec::with_capacity(self.containers.len());
        for entry in &self.containers {
            let parts: Vec<&str> = entry.split('|').filter(|part| !part.is_empty()).collect();
            let Some((container, codecs)) = parts.split_first() else {
                continue;
            };
            direct_play_profiles.push(DirectPlayProfile {
                r#type: DlnaProfileType::Audio,
                container: (*container).to_owned(),
                audio_codec: (!codecs.is_empty()).then(|| codecs.join(",")),
                video_codec: None,
            });
        }
        direct_play_profiles
    }

    fn transcoding_profile(&self) -> TranscodingProfile {
        TranscodingProfile {
            r#type: DlnaProfileType::Audio,
            container: self
                .transcoding_container
                .clone()
                .unwrap_or_else(|| "mp3".to_owned()),
            audio_codec: self.audio_codec.clone().unwrap_or_else(|| "mp3".to_owned()),
            protocol: self
                .transcoding_protocol
                .unwrap_or(MediaStreamProtocol::Http),
            break_on_non_key_frames: self.break_on_non_key_frames,
            max_audio_channels: self
                .transcoding_audio_channels
                .map(|channels| channels.to_string()),
            enable_audio_vbr_encoding: true,
            ..TranscodingProfile::default()
        }
    }

    fn codec_profiles(&self) -> Vec<CodecProfile> {
        let limits = [
            (
                ProfileConditionValue::AudioSampleRate,
                self.max_audio_sample_rate,
            ),
            (
                ProfileConditionValue::AudioBitDepth,
                self.max_audio_bit_depth,
            ),
            (
                ProfileConditionValue::AudioChannels,
                self.max_audio_channels,
            ),
        ];
        let mut conditions = Vec::new();
        for (property, limit) in limits {
            if let Some(limit) = limit {
                conditions.push(ProfileCondition {
                    condition: ProfileConditionType::LessThanEqual,
                    property,
                    value: Some(limit.to_string()),
                    is_required: false,
                });
            }
        }
        if conditions.is_empty() {
            return Vec::new();
        }
        vec![CodecProfile {
            r#type: CodecType::Audio,
            container: Some(self.containers.join(",")),
            conditions,
            ..CodecProfile::default()
        }]
    }
}

/// Whether a request's decisions are stored (ADR 0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecisionRecords {
    Store,
    /// A player's later range request of the same playback: decided
    /// again, recorded once already.
    Skip,
}

impl DecisionRecords {
    /// `Store` for a request that opens the stream: no `Range`, or one
    /// from the first byte. A player seeking or reading on asks from
    /// further in.
    fn of_request(headers: &HeaderMap) -> Self {
        let Some(range) = headers.get(header::RANGE) else {
            return Self::Store;
        };
        let first = range
            .to_str()
            .ok()
            .and_then(|value| value.trim().strip_prefix("bytes="))
            .and_then(|ranges| ranges.split(',').next())
            .and_then(|range| range.split('-').next())
            .map(str::trim);
        if first == Some("0") {
            Self::Store
        } else {
            Self::Skip
        }
    }
}

/// What `decide` worked out.
struct Decided {
    /// The playback decision for the query's profile on each source,
    /// sorted.
    response: PlaybackInfoResponse,
    /// The sources as loaded (for the answer, so they are not loaded
    /// again).
    sources: Vec<MediaSource>,
}

/// The playback decision for the query's profile on each source, and the
/// sources as loaded.
async fn decide(
    state: &AppState,
    item: &Item,
    user: Option<&UserDetails>,
    query: &UniversalQuery,
    caller: &Caller<'_>,
    records: DecisionRecords,
) -> Result<Decided, ApiError> {
    let profile = device_profile_dto::to_media_profile(&query.device_profile());
    let media_source_id = query.media_source_id.as_deref();
    let (mut response, sources) =
        playback_info::playback_info(state, item, user, media_source_id, VariantLimits::default())
            .await?;
    let loaded = sources.clone();
    let request = PlaybackRequest {
        media_source_id,
        max_streaming_bitrate: query.max_streaming_bitrate,
        start_time_ticks: query.start_time_ticks.unwrap_or(0),
        max_audio_channels: query.max_audio_channels,
        ..PlaybackRequest::default()
    };
    let prepare = |dto: &mut MediaSourceInfo| {
        dto.transcoding_container
            .clone_from(&query.transcoding_container);
        if let Some(protocol) = query.transcoding_protocol {
            dto.transcoding_sub_protocol = protocol;
        }
    };
    if !sources.is_empty() {
        // `SetDeviceSpecificData` needs the user (404 without one).
        let user = user.ok_or(ApiError::Exception(StatusCode::NOT_FOUND))?;
        let outcomes = playback_info::decide_each(
            state,
            item,
            &mut response,
            sources,
            &profile,
            user,
            &request,
            caller,
            &prepare,
        )?;
        if records == DecisionRecords::Store {
            let session = response.play_session_id.clone().unwrap_or_default();
            let context = DecisionContext {
                play_session_id: &session,
                user_id: user.id,
                device_id: caller.device_id,
                item,
            };
            playback_info::record_decisions(state, &context, outcomes).await?;
        }
    }
    playback_info::sort_media_sources(&mut response, query.max_streaming_bitrate);
    Ok(Decided {
        response,
        sources: loaded,
    })
}

/// `GET /Audio/{itemId}/universal` (`GetUniversalAudioStream`).
#[expect(clippy::too_many_arguments, reason = "axum extractors")]
async fn universal_audio(
    authorized: Authorized<Playback>,
    State(state): State<AppState>,
    target: UserItemTarget,
    origin: ClientOrigin,
    params: QueryParams,
    RawQuery(raw_query): RawQuery,
    negotiation: Negotiation,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let query = UniversalQuery::read(&params)?;
    let info = &authorized.auth.info;
    let (user, item) =
        media_info_routes::user_and_item(&state, info, target.user_id, target.item_id).await?;
    let device_id = info.device_id.as_deref();
    let stereo_downmix = match &user {
        Some(user) => playback_info::wants_stereo_downmix(&state, user.id, device_id).await?,
        None => false,
    };
    let learned = LearnedLimits::for_device(&state, device_id).await?;
    let overrides = DeviceOverride::for_device(&state, device_id).await?;
    let caller = Caller {
        device_id,
        token: info.token.as_deref(),
        is_local: state.is_in_local_network(origin.remote_ip),
        stereo_downmix,
        learned: &learned,
        overrides: overrides.as_ref(),
        client: info.client.as_deref(),
    };
    let records = DecisionRecords::of_request(&headers);
    let Decided { response, sources } =
        decide(&state, &item, user.as_ref(), &query, &caller, records).await?;
    let session = response.play_session_id.clone().unwrap_or_default();
    // Jellyfin indexes the first source: no source is a 500.
    let first = response
        .media_sources
        .first()
        .ok_or(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    // "SupportsDirectStream actually means can direct play" (Jellyfin).
    let is_static = first.supports_direct_stream;
    if !is_static {
        let http = UniversalHttp {
            state: &state,
            info,
            method: &method,
            headers: &headers,
            raw_query: raw_query.as_deref(),
        };
        let decided = UniversalSource {
            dto: first,
            sources,
        };
        return universal_transcode::transcode(http, &item, &query.ask(), decided, &session).await;
    }
    let stream = StreamRequest {
        item_id: item.id,
        container: None,
        static_flag: true,
        is_static: true,
        media_source_id: query.media_source_id.clone(),
        device_id: query.device_id.clone(),
        play_session_id: Some(session),
        live_stream_id: None,
    };
    let http = HttpCall {
        method: &method,
        headers: &headers,
        negotiation: &negotiation,
    };
    // The source `send_stream` would choose, of those loaded already.
    let source = static_stream::choose_source(sources, stream.media_source_id.as_deref(), item.id)?;
    stream_routes::send_source(&http, &stream, &source).await
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;
    use axum::http::HeaderValue;
    use axum::http::header;

    use super::DecisionRecords;

    fn records(range: Option<&'static str>) -> DecisionRecords {
        let mut headers = HeaderMap::new();
        if let Some(range) = range {
            headers.insert(header::RANGE, HeaderValue::from_static(range));
        }
        DecisionRecords::of_request(&headers)
    }

    #[test]
    fn only_a_request_from_the_start_records_its_decisions() {
        assert_eq!(records(None), DecisionRecords::Store, "no range");
        assert_eq!(records(Some("bytes=0-")), DecisionRecords::Store, "from 0");
        assert_eq!(
            records(Some("bytes= 0-1023")),
            DecisionRecords::Store,
            "from 0, spaced"
        );
        assert_eq!(records(Some("bytes=65536-")), DecisionRecords::Skip, "on");
        assert_eq!(
            records(Some("bytes=-500")),
            DecisionRecords::Skip,
            "the end"
        );
    }
}
