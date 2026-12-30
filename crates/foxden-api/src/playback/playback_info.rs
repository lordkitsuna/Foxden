//! `MediaInfoHelper`: an item's playback info (`GetPlaybackInfo`) and the
//! device-specific decision for each source (`SetDeviceSpecificData`,
//! `SetDeviceSpecificSubtitleInfo`, `SortMediaSources`).

use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::PermissionKind;
use foxden_db::NewPlaybackDecision;
use foxden_db::UserDetails;
use foxden_media::MediaOptions;
use foxden_media::MediaProtocol;
use foxden_media::MediaSource;
use foxden_media::PlayMethod;
use foxden_media::StreamBuilder;
use foxden_media::StreamInfo;
use foxden_media::assumed_encoders::AssumedEncoders;
use foxden_media::compatible_audio;
use foxden_media::device_profile;
use foxden_media::device_profile::EncodingContext;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::known_client;
use foxden_media::known_client::KnownClient;
use foxden_media::stereo_downmix;
use foxden_media::stream_url;
use foxden_media::stream_url::SubtitleRequest;
use foxden_media::video_copy;
use foxden_model::generated::enums::PlaybackErrorCode;
use foxden_model::generated::objects::MediaSourceInfo;
use foxden_model::generated::objects::PlaybackInfoResponse;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::MediaBatch;
use crate::dto::media_source_dto;
use crate::playback::device_override;
use crate::playback::device_override::DeviceOverride;
use crate::playback::safe_retry;
use crate::playback::safe_retry::LearnedLimits;
use crate::playback::transcode_backend;
use crate::rustpiped::remote_playback;
use crate::rustpiped::remote_playback::VariantLimits;

/// What the client asks of a playback decision.
#[derive(Debug, Clone, Copy)]
#[expect(clippy::struct_excessive_bools, reason = "PlaybackInfo's switches")]
pub struct PlaybackRequest<'a> {
    pub media_source_id: Option<&'a str>,
    pub max_streaming_bitrate: Option<i32>,
    pub start_time_ticks: i64,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
    pub max_audio_channels: Option<i32>,
    pub enable_direct_play: bool,
    pub enable_direct_stream: bool,
    pub enable_transcoding: bool,
    pub allow_video_stream_copy: bool,
    pub allow_audio_stream_copy: bool,
    pub always_burn_in_subtitle_when_transcoding: bool,
}

impl Default for PlaybackRequest<'_> {
    /// `GetPostedPlaybackInfo`'s defaults: everything allowed.
    fn default() -> Self {
        Self {
            media_source_id: None,
            max_streaming_bitrate: None,
            start_time_ticks: 0,
            audio_stream_index: None,
            subtitle_stream_index: None,
            max_audio_channels: None,
            enable_direct_play: true,
            enable_direct_stream: true,
            enable_transcoding: true,
            allow_video_stream_copy: true,
            allow_audio_stream_copy: true,
            always_burn_in_subtitle_when_transcoding: false,
        }
    }
}

/// Who asks: the device and token stream URLs carry, and whether the
/// client is on the local network (remote bitrate limits).
#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub device_id: Option<&'a str>,
    pub token: Option<&'a str>,
    pub is_local: bool,
    /// ADR 0011: the user wants stereo from the server on this device.
    pub stereo_downmix: bool,
    /// ADR 0019: the bolder layers this device failed with.
    pub learned: &'a LearnedLimits,
    /// ADR 0019: an administrator's settings for this device.
    pub overrides: Option<&'a DeviceOverride>,
    /// The client app's name (`Client=`), for its known limits (ADR 0073).
    pub client: Option<&'a str>,
}

/// Whether `user_id` asked for server-side stereo on `device_id` (ADR
/// 0011); never when the extension is off or the device is unknown.
///
/// # Errors
/// The query fails.
pub async fn wants_stereo_downmix(
    state: &AppState,
    user_id: Uuid,
    device_id: Option<&str>,
) -> Result<bool, ApiError> {
    let Some(device_id) = device_id.filter(|_| state.config.extensions().stereo_downmix) else {
        return Ok(false);
    };
    Ok(state
        .database
        .stereo_downmix()
        .is_enabled(user_id, device_id)
        .await?)
}

/// `GetPlaybackInfo`: the item's playable sources (only `media_source_id`
/// when given) with a new play session, or `NoCompatibleStream`. A
/// rustpiped video's source is its playlist, within `limits`.
///
/// # Errors
/// A query fails.
pub async fn playback_info(
    state: &AppState,
    item: &Item,
    user: Option<&UserDetails>,
    media_source_id: Option<&str>,
    limits: VariantLimits,
) -> Result<(PlaybackInfoResponse, Vec<MediaSource>), ApiError> {
    let batch = MediaBatch::load(state, std::slice::from_ref(item), user).await?;
    let wanted = media_source_id.filter(|id| !id.trim().is_empty());
    let mut sources: Vec<MediaSource> = playback_media_sources(&batch, item, user)
        .into_iter()
        .filter(|source| wanted.is_none_or(|wanted| source.id.eq_ignore_ascii_case(wanted)))
        .collect();
    let failure = |code| {
        let response = PlaybackInfoResponse {
            error_code: Some(code),
            ..PlaybackInfoResponse::default()
        };
        Ok((response, Vec::new()))
    };
    if sources.is_empty() {
        return failure(PlaybackErrorCode::NoCompatibleStream);
    }
    match remote_playback::playlist(state, item).await {
        Ok(Some(playlist)) => {
            for source in &mut sources {
                playlist.play_directly(source, limits);
            }
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(item = %item.id, %error, "a rustpiped video cannot be played");
            return failure(error.error_code());
        }
    }
    // ADR 0021: subtitles extracted before the client asks for them.
    state.media.subtitle_extractions.prepare(&sources);
    let dtos = sources
        .iter()
        .map(|source| {
            let file_item = batch.source_item(item, &source.id);
            let attachments = batch.attachments(file_item);
            media_source_dto::media_source_info(source, file_item, attachments, batch.ui_culture())
        })
        .collect();
    let response = PlaybackInfoResponse {
        error_code: None,
        media_sources: dtos,
        play_session_id: Some(Uuid::new_v4().simple().to_string()),
    };
    Ok((response, sources))
}

/// `MediaSourceManager.GetPlaybackMediaSources` for a library item: its
/// sources (its own, then its other versions', ADR 0080) without
/// placeholders (sources without a path).
#[must_use]
pub fn playback_media_sources(
    batch: &MediaBatch,
    item: &Item,
    user: Option<&UserDetails>,
) -> Vec<MediaSource> {
    batch
        .media_sources(item, user)
        .into_iter()
        .filter(|source| source.path.as_deref().is_some_and(|path| !path.is_empty()))
        .collect()
}

/// `SetDeviceSpecificData` for one source: the decision for `profile`,
/// written onto the source's DTO (methods, transcoding URL, container,
/// subtitle delivery, default streams, attachment URLs).
///
/// What it came to, when a decision was made.
///
/// # Errors
/// A profile condition Jellyfin cannot evaluate (400).
#[expect(clippy::too_many_arguments, reason = "SetDeviceSpecificData's inputs")]
pub fn set_device_specific_data(
    state: &AppState,
    item: &Item,
    dto: &mut MediaSourceInfo,
    mut source: MediaSource,
    profile: &device_profile::DeviceProfile,
    user: &UserDetails,
    request: &PlaybackRequest<'_>,
    caller: &Caller<'_>,
    play_session_id: &str,
) -> Result<Option<DecisionOutcome>, ApiError> {
    if !request.enable_direct_play {
        source.supports_direct_play = false;
    }
    if !request.enable_direct_stream || !request.allow_video_stream_copy {
        source.supports_direct_stream = false;
    }
    if !request.enable_transcoding {
        source.supports_transcoding = false;
    }
    // Jellyfin sets these on the returned source itself, so they show even
    // when no decision follows.
    dto.supports_direct_play = source.supports_direct_play;
    dto.supports_direct_stream = source.supports_direct_stream;
    dto.supports_transcoding = source.supports_transcoding;
    let is_audio = item.media_type == Some(MediaType::Audio);
    let source_id = source.id.clone();
    let mut options = decision_options(state, item, source, profile, user, request, caller);
    // ADR 0073: the known client's limits come first, so they never take
    // back what an administrator set for the device.
    let known = apply_known_client(&mut options, caller);
    let effect = apply_override(state, user, caller, &mut options);
    let builder = StreamBuilder::new(&AssumedEncoders);
    let mut applied = apply_layers(state, &builder, &mut options, caller, is_audio, known)?;
    let decide = |options| {
        if is_audio {
            builder.optimal_audio_stream(options)
        } else {
            builder.optimal_video_stream(options)
        }
        // Jellyfin throws an `ArgumentException`: a 400.
        .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))
    };
    let mut decision = decide(&options)?;
    let average;
    if peak_changes_nothing(decision.as_ref(), &applied, is_audio) {
        average = MediaOptions {
            use_peak_bitrate: false,
            ..options.clone()
        };
        decision = decide(&average)?;
        applied.names.retain(|name| name != PEAK_BITRATE_LAYER);
    }
    let mut outcome = None;
    if let Some(mut info) = decision {
        info.play_session_id = Some(play_session_id.to_owned());
        info.start_position_ticks = request.start_time_ticks;
        if !is_audio {
            keep_video_copy(state, &mut info, caller, &mut applied);
        }
        effect.record(&info, &mut applied);
        apply_decision(dto, &mut info, profile, user, is_audio, request, caller);
        transcode_backend::refuse_unservable(state, dto, &info, user, item.id, is_audio);
        outcome = Some(DecisionOutcome {
            media_source_id: source_id,
            play_method: info.play_method,
            transcode_reasons: info.transcode_reasons.names().map(str::to_owned).collect(),
            layers: applied.names,
            bolder: applied.bolder,
        });
    }
    set_attachment_urls(dto, item);
    Ok(outcome)
}

/// The decision's options: the source, the request's tracks and limits,
/// the remote bitrate limit, and the stereo-only layer (ADR 0011).
fn decision_options(
    state: &AppState,
    item: &Item,
    source: MediaSource,
    profile: &device_profile::DeviceProfile,
    user: &UserDetails,
    request: &PlaybackRequest<'_>,
    caller: &Caller<'_>,
) -> MediaOptions {
    let source_id = source.id.clone();
    let mut options = MediaOptions::new(profile.clone());
    options.media_sources = vec![source];
    options.device_id = caller.device_id.map(str::to_owned);
    options.item_id = Some(item.id);
    options.max_audio_channels = request.max_audio_channels;
    options.allow_audio_stream_copy = request.allow_audio_stream_copy;
    options.allow_video_stream_copy = request.allow_video_stream_copy;
    options.always_burn_in_subtitle_when_transcoding =
        request.always_burn_in_subtitle_when_transcoding;
    if request
        .media_source_id
        .is_some_and(|id| id.eq_ignore_ascii_case(&source_id))
    {
        options.media_source_id = Some(source_id);
        options.audio_stream_index = request.audio_stream_index;
        options.subtitle_stream_index = request.subtitle_stream_index;
    }
    let requested = request
        .max_streaming_bitrate
        .or(profile.max_streaming_bitrate);
    options.max_bitrate = max_bitrate(state, requested, user, caller.is_local);
    // "direct-stream http streaming is currently broken" (Jellyfin).
    options.enable_direct_stream = false;
    options.use_peak_bitrate = state.config.extensions().peak_bitrate;
    if caller.stereo_downmix {
        stereo_downmix::apply(&mut options);
    }
    options
}

/// What an administrator's settings did to a decision's options.
#[derive(Debug, Clone, Default)]
struct OverrideEffect {
    applied: bool,
    /// The relaxations were applied, for media with this characteristic.
    relaxing: Option<String>,
}

impl OverrideEffect {
    /// Records the layer, and as bolder when its relaxations ended in a
    /// direct play.
    fn record(self, info: &StreamInfo<'_>, applied: &mut AppliedLayers) {
        if !self.applied {
            return;
        }
        applied.names.push(device_override::LAYER.to_owned());
        if let Some(characteristic) = self
            .relaxing
            .filter(|_| info.play_method == PlayMethod::DirectPlay)
        {
            applied.bolder.push(safe_retry::bolder_key(
                device_override::LAYER,
                &characteristic,
            ));
        }
    }
}

/// Applies the device's settings: tightenings always, relaxations unless
/// the device failed with them for media like this (safe retry).
fn apply_override(
    state: &AppState,
    user: &UserDetails,
    caller: &Caller<'_>,
    options: &mut MediaOptions,
) -> OverrideEffect {
    let Some(settings) = caller.overrides else {
        return OverrideEffect::default();
    };
    settings.tighten(options);
    let mut effect = OverrideEffect {
        applied: true,
        relaxing: None,
    };
    if settings.relaxes() {
        let characteristic = options
            .media_sources
            .first()
            .map(device_override::characteristic)
            .unwrap_or_default();
        if !caller
            .learned
            .contains(device_override::LAYER, &characteristic)
        {
            settings.add_direct_play(options);
            if let Some(bitrate) = settings.max_streaming_bitrate {
                options.max_bitrate = max_bitrate(state, Some(bitrate), user, caller.is_local);
            }
            effect.relaxing = Some(characteristic);
        }
    }
    effect
}

/// The layers applied to a decision.
#[derive(Debug, Clone, Default)]
struct AppliedLayers {
    names: Vec<String>,
    /// The bolder ones, as `Layer:characteristic` (safe retry).
    bolder: Vec<String>,
}

/// ADR 0073: the caller's app's known limits, unless the device's
/// settings turn the layer off; the layers applied so far.
fn apply_known_client(options: &mut MediaOptions, caller: &Caller<'_>) -> AppliedLayers {
    let mut applied = AppliedLayers::default();
    let disabled = caller
        .overrides
        .is_some_and(|settings| settings.disables(known_client::LAYER));
    if let Some(known) = KnownClient::find(caller.client)
        && !disabled
    {
        known.apply(options);
        applied.names.push(known_client::LAYER.to_owned());
    }
    applied
}

/// Our layers over the faithful decision (ADR 0011, ADR 0019), as their
/// switches, the caller and what the device learned allow, after those
/// in `applied` (the known client's).
///
/// # Errors
/// A trial decision fails (400, as the decision itself would).
fn apply_layers(
    state: &AppState,
    builder: &StreamBuilder<'_>,
    options: &mut MediaOptions,
    caller: &Caller<'_>,
    is_audio: bool,
    mut applied: AppliedLayers,
) -> Result<AppliedLayers, ApiError> {
    let disabled = |layer: &str| {
        caller
            .overrides
            .is_some_and(|settings| settings.disables(layer))
    };
    if caller.stereo_downmix {
        applied.names.push(STEREO_DOWNMIX_LAYER.to_owned());
    }
    // Only ever stricter than the average: recorded, never bolder.
    let tightens = |source| foxden_media::stream_builder::peak_tightens(source, options, is_audio);
    if options.use_peak_bitrate && options.media_sources.first().is_some_and(tightens) {
        applied.names.push(PEAK_BITRATE_LAYER.to_owned());
    }
    let extensions = state.config.extensions();
    if !is_audio && extensions.compatible_audio_track && !disabled(compatible_audio::LAYER) {
        let better = compatible_audio::better_track(builder, options)
            .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
        let layer = compatible_audio::LAYER;
        let allowed = better.filter(|track| !caller.learned.contains(layer, &track.characteristic));
        if let Some(track) = allowed {
            options.media_source_id = options
                .media_sources
                .first()
                .map(|source| source.id.clone());
            options.audio_stream_index = Some(track.index);
            applied.names.push(layer.to_owned());
            applied
                .bolder
                .push(safe_retry::bolder_key(layer, &track.characteristic));
        }
    }
    Ok(applied)
}

/// ADR 0019 layer 3: a transcode only for the audio keeps the video for
/// copying, unless the switch is off or the device failed with it.
fn keep_video_copy(
    state: &AppState,
    info: &mut StreamInfo<'_>,
    caller: &Caller<'_>,
    applied: &mut AppliedLayers,
) {
    let disabled = caller
        .overrides
        .is_some_and(|settings| settings.disables(video_copy::LAYER));
    if !state.config.extensions().video_copy || disabled {
        return;
    }
    let layer = video_copy::LAYER;
    let candidate = video_copy::candidate(info)
        .filter(|copy| !caller.learned.contains(layer, &copy.characteristic));
    if let Some(copy) = candidate {
        video_copy::apply(info, &copy);
        applied.names.push(layer.to_owned());
        applied
            .bolder
            .push(safe_retry::bolder_key(layer, &copy.characteristic));
    }
}

/// Whether the peak bitrate layer made a video a transcode that copies
/// the video at its bit rate anyway: the same peaks reach the client
/// over HLS, so the average's decision stands (ADR 0019, user decision
/// 2026-12-19).
fn peak_changes_nothing(
    decision: Option<&StreamInfo<'_>>,
    applied: &AppliedLayers,
    is_audio: bool,
) -> bool {
    let peak_applied = applied.names.iter().any(|name| name == PEAK_BITRATE_LAYER);
    peak_applied
        && !is_audio
        && decision.is_some_and(|info| {
            info.play_method == PlayMethod::Transcode
                && foxden_media::stream_builder::keeps_video_bitrate(info)
        })
}

/// The peak bitrate layer's name in decision records (ADR 0019).
pub const PEAK_BITRATE_LAYER: &str = "PeakBitrate";

/// The stereo-only layer's name in decision records.
pub const STEREO_DOWNMIX_LAYER: &str = "StereoDownmix";

/// What a decision came to, for the records (ADR 0019).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionOutcome {
    pub media_source_id: String,
    pub play_method: PlayMethod,
    pub transcode_reasons: Vec<String>,
    /// Our layers applied to the decision.
    pub layers: Vec<String>,
    /// The bolder ones, as `Layer:characteristic`.
    pub bolder: Vec<String>,
}

/// Where a play session's decisions come from.
#[derive(Debug, Clone, Copy)]
pub struct DecisionContext<'a> {
    pub play_session_id: &'a str,
    pub user_id: Uuid,
    pub device_id: Option<&'a str>,
    pub item: &'a Item,
}

/// `SetDeviceSpecificData` for each source of `response` (after
/// `prepare`, which sets what the caller fixes on every source), then the
/// records of what the decisions came to.
///
/// # Errors
/// A decision fails (400) or the records cannot be written.
#[expect(clippy::too_many_arguments, reason = "SetDeviceSpecificData's inputs")]
pub async fn decide_sources(
    state: &AppState,
    item: &Item,
    response: &mut PlaybackInfoResponse,
    sources: Vec<MediaSource>,
    profile: &device_profile::DeviceProfile,
    user: &UserDetails,
    request: &PlaybackRequest<'_>,
    caller: &Caller<'_>,
    prepare: &(dyn Fn(&mut MediaSourceInfo) + Sync),
) -> Result<(), ApiError> {
    let outcomes = decide_each(
        state, item, response, sources, profile, user, request, caller, prepare,
    )?;
    let session = response.play_session_id.clone().unwrap_or_default();
    let context = DecisionContext {
        play_session_id: &session,
        user_id: user.id,
        device_id: caller.device_id,
        item,
    };
    record_decisions(state, &context, outcomes).await
}

/// `decide_sources` without the records: what each decision came to,
/// for the caller to record or not.
///
/// # Errors
/// A decision fails (400).
#[expect(clippy::too_many_arguments, reason = "SetDeviceSpecificData's inputs")]
pub fn decide_each(
    state: &AppState,
    item: &Item,
    response: &mut PlaybackInfoResponse,
    sources: Vec<MediaSource>,
    profile: &device_profile::DeviceProfile,
    user: &UserDetails,
    request: &PlaybackRequest<'_>,
    caller: &Caller<'_>,
    prepare: &(dyn Fn(&mut MediaSourceInfo) + Sync),
) -> Result<Vec<DecisionOutcome>, ApiError> {
    let session = response.play_session_id.clone().unwrap_or_default();
    let mut outcomes = Vec::new();
    for (dto, source) in response.media_sources.iter_mut().zip(sources) {
        prepare(dto);
        let outcome = set_device_specific_data(
            state, item, dto, source, profile, user, request, caller, &session,
        )?;
        outcomes.extend(outcome);
    }
    Ok(outcomes)
}

/// Stores `outcomes` when decision records are on (ADR 0019), and a
/// device's while the safe retry is on even without them: it learns only
/// from the device's stored decisions (its latest one for the item).
///
/// # Errors
/// The write fails.
pub async fn record_decisions(
    state: &AppState,
    context: &DecisionContext<'_>,
    outcomes: Vec<DecisionOutcome>,
) -> Result<(), ApiError> {
    let extensions = state.config.extensions();
    let for_safe_retry = extensions.safe_retry && context.device_id.is_some();
    if !extensions.decision_records && !for_safe_retry {
        return Ok(());
    }
    let mut decisions = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        decisions.push(NewPlaybackDecision {
            play_session_id: context.play_session_id.to_owned(),
            user_id: context.user_id,
            device_id: context.device_id.map(str::to_owned),
            item_id: context.item.id.as_uuid(),
            media_source_id: outcome.media_source_id,
            play_method: outcome.play_method.as_str().to_owned(),
            transcode_reasons: outcome.transcode_reasons,
            layers: outcome.layers,
            bolder: outcome.bolder,
        });
    }
    state
        .database
        .playback_decisions()
        .record(&decisions)
        .await?;
    Ok(())
}

/// Each attachment's `DeliveryUrl`.
fn set_attachment_urls(dto: &mut MediaSourceInfo, item: &Item) {
    if let Some(attachments) = &mut dto.media_attachments {
        let item_id = item.id.as_uuid().hyphenated();
        let source_id = dto.id.clone().unwrap_or_default();
        for attachment in attachments {
            attachment.delivery_url = Some(format!(
                "/Videos/{item_id}/{source_id}/Attachments/{}",
                attachment.index
            ));
        }
    }
}

/// The decision's effects on the source DTO.
fn apply_decision(
    dto: &mut MediaSourceInfo,
    info: &mut StreamInfo<'_>,
    profile: &device_profile::DeviceProfile,
    user: &UserDetails,
    is_audio: bool,
    request: &PlaybackRequest<'_>,
    caller: &Caller<'_>,
) {
    // What the stream builder wrote onto Jellyfin's source.
    if let Some(transcoding) = &info.source_transcoding {
        dto.transcoding_container.clone_from(&transcoding.container);
        dto.transcoding_sub_protocol = by_name(transcoding.sub_protocol.as_str());
    }
    if let Some(container) = &info.source_container {
        dto.container = Some(container.clone());
    }
    cap_channels(dto, info);
    dto.supports_direct_play = info.play_method == PlayMethod::DirectPlay;
    // Players do not handle this set by the play method; direct streaming
    // is off, so only a direct play counts.
    dto.supports_direct_stream = info.play_method == PlayMethod::DirectPlay;
    let media_type = info.media_type;
    dto.supports_transcoding = info.play_method == PlayMethod::DirectStream
        || dto.transcoding_container.is_some()
        || profile.transcoding_profiles.iter().any(|candidate| {
            candidate.kind == media_type && candidate.context == EncodingContext::Streaming
        });
    let can = |permission| user.has_permission(permission);
    if is_audio && !can(PermissionKind::EnableAudioPlaybackTranscoding) {
        dto.supports_transcoding = false;
    }
    let video_rights = [
        PermissionKind::EnableAudioPlaybackTranscoding,
        PermissionKind::EnableVideoPlaybackTranscoding,
        PermissionKind::EnablePlaybackRemuxing,
    ];
    if !is_audio && !video_rights.into_iter().any(can) {
        dto.supports_transcoding = false;
    }
    // `ForceRemoteSourceTranscoding` is not applied: the only remote
    // sources are Renard videos, which play from Renard or through the
    // relay, and forcing a re-encode of each would cost much for no gain
    // (an owner decision, 2026-12-29).
    if !dto.supports_direct_play && (dto.supports_transcoding || dto.supports_direct_stream) {
        info.play_method = PlayMethod::Transcode;
        let mut url = stream_url::to_url(info, None, caller.token, None);
        if !request.allow_video_stream_copy {
            url.push_str("&allowVideoStreamCopy=false");
        }
        if !request.allow_audio_stream_copy {
            url.push_str("&allowAudioStreamCopy=false");
        }
        if info.always_burn_in_subtitle_when_transcoding {
            url.push_str("&alwaysBurnInSubtitleWhenTranscoding=true");
        }
        dto.transcoding_url = Some(url);
    }
    set_subtitle_info(dto, info, profile, caller);
    dto.default_audio_stream_index = info.audio_stream_index;
}

/// The channel count Jellyfin writes onto the target audio stream.
fn cap_channels(dto: &mut MediaSourceInfo, info: &StreamInfo<'_>) {
    let (Some(channels), Some(target)) = (info.capped_source_channels, info.target_audio_stream())
    else {
        return;
    };
    let streams = dto.media_streams.iter_mut().flatten();
    for stream in streams.filter(|stream| {
        stream.index == target.index && stream.r#type.as_str() == MediaStreamType::Audio.as_str()
    }) {
        stream.channels = Some(channels);
    }
}

/// `SetDeviceSpecificSubtitleInfo`: each subtitle stream's delivery, and
/// the URL of external ones.
fn set_subtitle_info(
    dto: &mut MediaSourceInfo,
    info: &StreamInfo<'_>,
    profile: &device_profile::DeviceProfile,
    caller: &Caller<'_>,
) {
    // Only the delivery and URL are used here.
    let no_title = |_: &MediaStream| None;
    let request = SubtitleRequest {
        profiles: &profile.subtitle_profiles,
        selected_only: false,
        all_profiles: false,
        base_url: "-",
        access_token: caller.token,
        display_title: &no_title,
    };
    let subtitles = stream_url::subtitle_profiles(info, &request);
    dto.default_subtitle_stream_index = info.subtitle_stream_index;
    let streams = dto.media_streams.iter_mut().flatten();
    for stream in
        streams.filter(|stream| stream.r#type.as_str() == MediaStreamType::Subtitle.as_str())
    {
        for subtitle in subtitles
            .iter()
            .filter(|subtitle| subtitle.index == stream.index)
        {
            stream.delivery_method = Some(by_name(subtitle.delivery_method.as_str()));
            if subtitle.delivery_method == SubtitleDeliveryMethod::External {
                stream.delivery_url = subtitle
                    .url
                    .as_deref()
                    .map(|url| url.trim_start_matches('-').to_owned());
                stream.is_external_url = Some(subtitle.is_external_url);
            }
        }
    }
}

/// The limits a rustpiped video's variant is chosen within: the
/// bitrate `decision_options` will hold the client to.
#[must_use]
pub fn variant_limits(
    state: &AppState,
    requested: Option<i32>,
    profile: Option<&device_profile::DeviceProfile>,
    user: Option<&UserDetails>,
    is_local: bool,
) -> VariantLimits {
    let requested = requested.or_else(|| profile.and_then(|profile| profile.max_streaming_bitrate));
    let max_bitrate = match user {
        Some(user) => max_bitrate(state, requested, user, is_local),
        None => requested,
    };
    VariantLimits {
        max_bitrate: max_bitrate.map(i64::from).filter(|bitrate| *bitrate > 0),
        ..VariantLimits::default()
    }
}

/// `GetMaxBitrate`: a remote client is held to the user's (else the
/// server's) remote bitrate limit.
fn max_bitrate(
    state: &AppState,
    requested: Option<i32>,
    user: &UserDetails,
    is_local: bool,
) -> Option<i32> {
    let mut limit = user.remote_client_bitrate_limit.unwrap_or(0);
    if limit <= 0 {
        limit = state.config.server().remote_client_bitrate_limit;
    }
    if limit > 0 && !is_local {
        return Some(requested.unwrap_or(limit).min(limit));
    }
    requested
}

/// `SortMediaSources`: direct play of files first, then direct methods,
/// files, and sources within the bitrate; otherwise as listed.
pub fn sort_media_sources(response: &mut PlaybackInfoResponse, max_bitrate: Option<i32>) {
    response.media_sources.sort_by_key(|source| {
        let is_file = source.protocol.as_str() == MediaProtocol::File.as_str();
        let within = match (max_bitrate, source.bitrate) {
            (Some(limit), Some(bitrate)) => {
                if bitrate <= limit {
                    0
                } else {
                    2
                }
            }
            _ => 1,
        };
        (
            !(source.supports_direct_play && is_file),
            !(source.supports_direct_play || source.supports_direct_stream),
            !is_file,
            within,
        )
    });
}

/// The DTO value with the same Jellyfin name.
fn by_name<T: std::str::FromStr>(name: &str) -> T {
    name.parse()
        .ok()
        .expect("foxden-media mirrors the wire enums")
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::enums;
    use foxden_model::generated::objects::MediaSourceInfo;
    use foxden_model::generated::objects::PlaybackInfoResponse;

    fn source(
        id: &str,
        protocol: enums::MediaProtocol,
        direct: (bool, bool),
        bitrate: Option<i32>,
    ) -> MediaSourceInfo {
        MediaSourceInfo {
            id: Some(id.to_owned()),
            protocol,
            supports_direct_play: direct.0,
            supports_direct_stream: direct.1,
            bitrate,
            ..MediaSourceInfo::default()
        }
    }

    fn sorted(sources: Vec<MediaSourceInfo>, max_bitrate: Option<i32>) -> Vec<String> {
        let mut response = PlaybackInfoResponse {
            media_sources: sources,
            ..PlaybackInfoResponse::default()
        };
        super::sort_media_sources(&mut response, max_bitrate);
        let ids = response
            .media_sources
            .into_iter()
            .filter_map(|source| source.id);
        ids.collect()
    }

    #[test]
    fn direct_files_then_direct_methods_then_files_then_bitrate() {
        use enums::MediaProtocol::File;
        use enums::MediaProtocol::Http;
        let sources = vec![
            source("transcoded-big", File, (false, false), Some(9_000)),
            source("transcoded-unknown", File, (false, false), None),
            source("transcoded-small", File, (false, false), Some(1_000)),
            source("remote-direct", Http, (true, false), None),
            source("remote", Http, (false, false), None),
            source("streamed-file", File, (false, true), None),
            source("direct-file", File, (true, false), None),
        ];
        assert_eq!(
            sorted(sources.clone(), Some(5_000)),
            [
                "direct-file",
                "streamed-file",
                "remote-direct",
                "transcoded-small",
                "transcoded-unknown",
                "transcoded-big",
                "remote",
            ]
        );
        let unlimited = sorted(sources, None);
        assert_eq!(
            unlimited[3..6],
            ["transcoded-big", "transcoded-unknown", "transcoded-small"],
            "as listed"
        );
    }
}
