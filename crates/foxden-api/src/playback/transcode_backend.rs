//! `refuse_unservable`: PlaybackInfo's part of the fallback policy (docs/architecture.md
//! section 1). When a source's decision needs a transcode no media
//! backend can carry out (the `Fail` policy, or no ffmpeg), the source is
//! reported as one the user may not transcode: `SupportsTranscoding`
//! false and no `TranscodingUrl`, so clients show that it cannot play.

use foxden_core::ItemId;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_media::EncodingJob;
use foxden_media::StreamInfo;
use foxden_media::backend_chain::FallbackPolicy;
use foxden_media::device_profile::StreamProtocol;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_model::generated::objects::MediaSourceInfo;

use crate::AppState;
use crate::QueryParams;
use crate::playback::encoding_query;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use foxden_media::transcoding_job::TranscodingJobKind;

/// Clears the source's transcoding when no backend serves the request its
/// `TranscodingUrl` would make.
pub fn refuse_unservable(
    state: &AppState,
    dto: &mut MediaSourceInfo,
    info: &StreamInfo<'_>,
    user: &UserDetails,
    item_id: ItemId,
    is_audio: bool,
) {
    let Some(url) = dto.transcoding_url.as_deref() else {
        return;
    };
    let reasons = if info.sub_protocol == StreamProtocol::Hls {
        hls_declines(state, info, user, item_id, is_audio, url)
    } else if state.config.transcoding().fallback_policy() == FallbackPolicy::Fail {
        // Progressive transcodes always need ffmpeg.
        Some("the Fail policy leaves out ffmpeg".to_owned())
    } else if state.media.ffmpeg.is_none() {
        Some("no ffmpeg binary was found".to_owned())
    } else {
        None
    };
    if let Some(reasons) = reasons {
        tracing::info!(source = ?dto.id, %reasons, "the source cannot be transcoded");
        dto.supports_transcoding = false;
        dto.transcoding_url = None;
    }
}

/// Why no backend takes the HLS job the URL asks for (`None` when one
/// does, or the URL cannot be read back).
fn hls_declines(
    state: &AppState,
    info: &StreamInfo<'_>,
    user: &UserDetails,
    item_id: ItemId,
    is_audio: bool,
    url: &str,
) -> Option<String> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let params = QueryParams::from_query(query);
    let kind = if is_audio {
        RequestKind::Audio
    } else {
        RequestKind::Video
    };
    let request = encoding_query::read(item_id, &params, kind, HlsAction::Master).ok()?;
    let permissions = TranscodePermissions {
        video: user.has_permission(PermissionKind::EnableVideoPlaybackTranscoding),
        audio: user.has_permission(PermissionKind::EnableAudioPlaybackTranscoding),
    };
    let job = EncodingJob::new(
        request,
        info.media_source.clone(),
        !is_audio,
        TranscodingJobKind::Hls,
        "m3u8",
        permissions,
        state.encoder_options(),
    );
    let selection = state.backends().select(&job);
    if selection.chosen.is_some() {
        return None;
    }
    let reasons: Vec<String> = selection
        .declines
        .iter()
        .map(|decline| format!("{}: {}", decline.backend, decline.reason))
        .collect();
    Some(reasons.join("; "))
}
