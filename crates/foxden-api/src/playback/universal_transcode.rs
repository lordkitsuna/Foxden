//! `GetUniversalAudioStream` when the first source does not play
//! directly: an HLS audio master playlist built from an
//! `HlsAudioRequestDto` (its variant and segments then go through the
//! audio HLS routes), or a progressive transcode built from a
//! `StreamingRequestDto` (`AudioHelper.GetAudioStream`). The requests are
//! made here field by field as the controller fills those DTOs.

use std::collections::BTreeMap;

use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::header;
use axum::response::Response;
use foxden_core::Item;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::device_profile::EncodingContext;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_model::generated::enums::MediaStreamProtocol;
use foxden_model::generated::objects::MediaSourceInfo;

use crate::ApiError;
use crate::AppState;
use crate::hls::dynamic_hls_routes;
use crate::hls::dynamic_hls_routes::MasterCall;
use crate::hls::hls_call;
use crate::playback::progressive_transcode;
use crate::playback::progressive_transcode::ProgressiveCall;
use crate::playback::static_stream;
use crate::playback::stream_routes;
use foxden_auth::AuthorizationInfo;

/// HLS segments ffmpeg can write.
const HLS_CONTAINERS: [&str; 2] = ["ts", "mp4"];

/// What the universal query asks of a transcode.
#[derive(Debug, Clone, Default)]
pub(crate) struct UniversalAsk {
    pub media_source_id: Option<String>,
    pub device_id: Option<String>,
    pub audio_codec: Option<String>,
    pub max_audio_channels: Option<i32>,
    pub max_streaming_bitrate: Option<i32>,
    pub audio_bit_rate: Option<i32>,
    pub start_time_ticks: Option<i64>,
    pub transcoding_container: Option<String>,
    pub max_audio_sample_rate: Option<i32>,
    pub max_audio_bit_depth: Option<i32>,
    pub break_on_non_key_frames: bool,
    pub enable_audio_vbr_encoding: bool,
}

/// The request the answer is for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UniversalHttp<'a> {
    pub state: &'a AppState,
    pub info: &'a AuthorizationInfo,
    pub method: &'a Method,
    pub headers: &'a HeaderMap,
    pub raw_query: Option<&'a str>,
}

/// The decided first source, and the item's sources as the decision
/// loaded them.
pub(crate) struct UniversalSource<'a> {
    pub dto: &'a MediaSourceInfo,
    pub sources: Vec<MediaSource>,
}

/// The transcode of `source.dto` (the decided first source) of `item`.
///
/// # Errors
/// No backend or ffmpeg (500), or the source is gone.
pub(crate) async fn transcode(
    http: UniversalHttp<'_>,
    item: &Item,
    ask: &UniversalAsk,
    source: UniversalSource<'_>,
    play_session_id: &str,
) -> Result<Response, ApiError> {
    let UniversalSource {
        dto: source,
        sources,
    } = source;
    let hls = source.transcoding_sub_protocol == MediaStreamProtocol::Hls;
    let request = encoding_request(http.info, item, ask, source, play_session_id);
    // The source `source_of` would choose, of those loaded already.
    let mut media =
        static_stream::choose_source(sources, request.media_source_id.as_deref(), item.id)?;
    static_stream::for_transcoder(http.state, item, &mut media, &request, false).await?;
    let kind = if hls {
        TranscodingJobKind::Hls
    } else {
        TranscodingJobKind::Progressive
    };
    let extension = if hls { "m3u8" } else { "" };
    let job = EncodingJob::new(
        request,
        media,
        false,
        kind,
        extension,
        hls_call::permissions(http.info),
        http.state.encoder_options(),
    );
    stream_routes::choose_backend(http.state, &job)?;
    if hls {
        let master = MasterCall {
            method: http.method,
            raw_query: http.raw_query,
            access_token: http.info.token.as_deref().unwrap_or_default(),
            // The universal route is audio's: no `VideoRequest`, so no
            // trickplay and no extra entries.
            trickplay: &[],
            extras: &[],
        };
        return dynamic_hls_routes::master_response(&master, &job, &BTreeMap::new());
    }
    let container = progressive_transcode::output_container(&job, None);
    let user_agent = http
        .headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let call = ProgressiveCall {
        state: http.state,
        method: http.method,
        user_agent,
        video: false,
    };
    progressive_transcode::transcode(call, &job, &container).await
}

/// The caller's request for `source`: HLS when the decision says so,
/// else progressive, carrying the caller's own device (a non-administrator's
/// `deviceId` naming another device would reach that device's jobs).
fn encoding_request(
    info: &AuthorizationInfo,
    item: &Item,
    ask: &UniversalAsk,
    source: &MediaSourceInfo,
    play_session_id: &str,
) -> EncodingRequest {
    let reasons = transcode_reasons(source);
    let mut request = if source.transcoding_sub_protocol == MediaStreamProtocol::Hls {
        hls_request(item, ask, source, play_session_id, reasons)
    } else {
        progressive_request(item, ask, source, play_session_id, reasons)
    };
    request.user_id = info.user_id;
    hls_call::own_device(&mut request, info);
    request
}

/// `MediaSourceInfo.TranscodeReasons` (not serialized): the
/// `TranscodeReasons` of the decision's transcoding URL. Jellyfin prints
/// the flags enum (`A, B`) and appends it unencoded to the variant URL;
/// a space is not valid there, so the URL's own form (`A,B`) is kept.
fn transcode_reasons(source: &MediaSourceInfo) -> Option<String> {
    let url = source.transcoding_url.as_deref()?;
    let (_, query) = url.split_once('?')?;
    let reasons = form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key.eq_ignore_ascii_case("TranscodeReasons"))
        .map(|(_, value)| value.into_owned())?;
    let names: Vec<&str> = reasons
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(","))
}

/// The fields both requests share.
fn base_request(
    item: &Item,
    ask: &UniversalAsk,
    play_session_id: &str,
    reasons: Option<String>,
) -> EncodingRequest {
    let mut request = EncodingRequest::new(item.id);
    request.is_static = false;
    request.play_session_id = Some(play_session_id.to_owned());
    request.media_source_id.clone_from(&ask.media_source_id);
    request.device_id.clone_from(&ask.device_id);
    request.enable_auto_stream_copy = true;
    request.allow_audio_stream_copy = true;
    request.allow_video_stream_copy = true;
    request.break_on_non_key_frames = ask.break_on_non_key_frames;
    request.audio_sample_rate = ask.max_audio_sample_rate;
    request.max_audio_channels = ask.max_audio_channels;
    request.max_audio_bit_depth = ask.max_audio_bit_depth;
    request.audio_bit_rate = ask.audio_bit_rate.or(ask.max_streaming_bitrate);
    request.start_time_ticks = ask.start_time_ticks;
    request.transcode_reasons = reasons;
    request.context = EncodingContext::Static;
    request
}

/// The `HlsAudioRequestDto`: segments in the decided container when ffmpeg
/// can segment it, else the asked one, else MPEG-TS; a copy when only
/// the container did not fit.
fn hls_request(
    item: &Item,
    ask: &UniversalAsk,
    source: &MediaSourceInfo,
    play_session_id: &str,
    reasons: Option<String>,
) -> EncodingRequest {
    let segment_container = segment_container(
        ask.transcoding_container.as_deref(),
        source.transcoding_container.as_deref(),
    );
    let container_only = reasons.as_deref() == Some("ContainerNotSupported");
    let mut request = base_request(item, ask, play_session_id, reasons);
    request.container = Some(".m3u8".to_owned());
    request.segment_container = Some(segment_container);
    request.audio_codec = if container_only {
        Some("copy".to_owned())
    } else {
        ask.audio_codec.clone()
    };
    request.subtitle_method = SubtitleDeliveryMethod::Hls;
    request.require_avc = false;
    request.deinterlace = false;
    request.require_non_anamorphic = false;
    request.enable_mpegts_m2ts_mode = false;
    request.enable_adaptive_bitrate_streaming = false;
    request.enable_audio_vbr_encoding = ask.enable_audio_vbr_encoding;
    request
}

/// The decided container when ffmpeg can segment it, else the asked one
/// when it can, else MPEG-TS.
fn segment_container(asked: Option<&str>, decided: Option<&str>) -> String {
    let segmentable = |container: Option<&str>| {
        container
            .filter(|container| {
                HLS_CONTAINERS
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(container))
            })
            .map(str::to_owned)
    };
    segmentable(decided)
        .or_else(|| segmentable(asked))
        .unwrap_or_else(|| "ts".to_owned())
}

/// The `StreamingRequestDto` of the progressive transcode.
fn progressive_request(
    item: &Item,
    ask: &UniversalAsk,
    source: &MediaSourceInfo,
    play_session_id: &str,
    reasons: Option<String>,
) -> EncodingRequest {
    let mut request = base_request(item, ask, play_session_id, reasons);
    request.container = Some(format!(
        ".{}",
        source.transcoding_container.as_deref().unwrap_or_default()
    ));
    request.audio_codec.clone_from(&ask.audio_codec);
    request.audio_channels = ask.max_audio_channels;
    request.copy_timestamps = true;
    request.subtitle_method = SubtitleDeliveryMethod::Embed;
    request
}

#[cfg(test)]
mod tests {
    use foxden_auth::AuthorizationInfo;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_model::generated::enums::MediaStreamProtocol;
    use foxden_model::generated::objects::MediaSourceInfo;

    use super::UniversalAsk;

    #[test]
    fn transcodes_carry_the_callers_own_device() {
        let item = Item::new(
            ItemId::from_uuid(uuid::Uuid::nil()),
            ItemKind::Audio,
            "Song",
        );
        let ask = UniversalAsk {
            device_id: Some("someone-else".to_owned()),
            ..UniversalAsk::default()
        };
        let caller = AuthorizationInfo {
            device_id: Some("mine".to_owned()),
            is_authenticated: true,
            ..AuthorizationInfo::default()
        };
        for protocol in [MediaStreamProtocol::Http, MediaStreamProtocol::Hls] {
            let source = MediaSourceInfo {
                transcoding_sub_protocol: protocol,
                ..MediaSourceInfo::default()
            };
            let request = super::encoding_request(&caller, &item, &ask, &source, "session");
            assert_eq!(
                request.device_id.as_deref(),
                Some("mine"),
                "{protocol:?}: the caller's device, not the query's"
            );
        }
    }

    #[test]
    fn segment_containers() {
        assert_eq!(
            super::segment_container(Some("mp4"), Some("TS")),
            "TS",
            "the decided one first"
        );
        assert_eq!(super::segment_container(Some("mp4"), Some("mp3")), "mp4");
        assert_eq!(super::segment_container(Some("aac"), None), "ts");
    }

    #[test]
    fn reasons_from_the_transcoding_url() {
        let source = |url: &str| MediaSourceInfo {
            transcoding_url: Some(url.to_owned()),
            ..MediaSourceInfo::default()
        };
        let reasons = |url: &str| super::transcode_reasons(&source(url));
        assert_eq!(
            reasons("/Audio/x/universal?a=1&TranscodeReasons=ContainerNotSupported%2CAudioCodecNotSupported").as_deref(),
            Some("ContainerNotSupported,AudioCodecNotSupported")
        );
        assert_eq!(
            reasons("/x?TranscodeReasons=ContainerNotSupported").as_deref(),
            Some("ContainerNotSupported")
        );
        assert_eq!(reasons("/x?a=1"), None);
        assert_eq!(reasons("/x"), None);
    }
}
