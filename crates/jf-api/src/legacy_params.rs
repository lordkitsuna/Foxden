//! `StreamingHelpers.ParseParams`: the legacy `Params` value, `;`-separated
//! request values by position, applied over the bound query.

use core::str::FromStr;

use axum::http::StatusCode;
use jf_media::EncodingRequest;
use jf_media::device_profile::SubtitleDeliveryMethod;

use crate::ApiError;

/// Which request DTO the values go into: only `VideoRequestDto`
/// requests take the video values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Video,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the audio HLS routes come with P11.4d")
    )]
    Audio,
}

/// `EncodingHelper.ContainerValidationRegex`, which codec names must match.
fn is_valid_codec_name(value: &str) -> bool {
    value.chars().count() <= 40
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ',' | '|'))
}

/// `int.Parse`/`long.Parse`/`float.Parse`: a value that does not parse
/// throws, which Jellyfin answers with 500.
fn number<T: FromStr>(value: &str) -> Result<T, ApiError> {
    value
        .trim()
        .parse::<T>()
        .map_err(|_| ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))
}

fn is_true(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

/// Applies `legacy` to a `kind` request.
///
/// # Errors
/// A number that does not parse (500).
pub fn apply(
    request: &mut EncodingRequest,
    legacy: &str,
    kind: RequestKind,
) -> Result<(), ApiError> {
    let is_video = kind == RequestKind::Video;
    for (position, value) in legacy.split(';').enumerate() {
        if value.trim().is_empty() {
            continue;
        }
        if position <= 14 {
            apply_early(request, position, value, is_video)?;
        } else {
            apply_late(request, position, value, is_video)?;
        }
    }
    Ok(())
}

/// Positions 0 to 14 (0, the device profile id, is ignored).
fn apply_early(
    request: &mut EncodingRequest,
    position: usize,
    value: &str,
    is_video: bool,
) -> Result<(), ApiError> {
    let owned = || Some(value.to_owned());
    match position {
        1 => request.device_id = owned(),
        2 => request.media_source_id = owned(),
        3 => request.is_static = is_true(value),
        4 if is_video && is_valid_codec_name(value) => request.video_codec = owned(),
        5 if is_valid_codec_name(value) => request.audio_codec = owned(),
        6 if is_video => request.audio_stream_index = Some(number(value)?),
        7 if is_video => request.subtitle_stream_index = Some(number(value)?),
        8 if is_video => request.video_bit_rate = Some(number(value)?),
        9 => request.audio_bit_rate = Some(number(value)?),
        10 => request.max_audio_channels = Some(number(value)?),
        11 if is_video => request.max_framerate = Some(number(value)?),
        12 if is_video => request.max_width = Some(number(value)?),
        13 if is_video => request.max_height = Some(number(value)?),
        14 => request.start_time_ticks = Some(number(value)?),
        _ => {}
    }
    Ok(())
}

/// Positions 15 to 33 (19 cabac, 21 the API key and 23 the item id are
/// ignored).
fn apply_late(
    request: &mut EncodingRequest,
    position: usize,
    value: &str,
    is_video: bool,
) -> Result<(), ApiError> {
    let owned = || Some(value.to_owned());
    match position {
        // `Regex.IsMatch` unanchored: any digit will do.
        15 if is_video && value.bytes().any(|byte| byte.is_ascii_digit()) => {
            request.level = owned()
        }
        16 if is_video => request.max_ref_frames = Some(number(value)?),
        17 if is_video => request.max_video_bit_depth = Some(number(value)?),
        18 if is_video && is_valid_codec_name(value) => request.profile = owned(),
        20 => request.play_session_id = owned(),
        22 => request.live_stream_id = owned(),
        24 if is_video => request.copy_timestamps = is_true(value),
        25 if is_video => {
            if let Some(method) = SubtitleDeliveryMethod::from_name(value) {
                request.subtitle_method = method;
            }
        }
        26 => request.transcoding_max_audio_channels = Some(number(value)?),
        27 if is_video => request.enable_subtitles_in_manifest = is_true(value),
        28 => request.tag = owned(),
        29 if is_video => request.require_avc = is_true(value),
        30 if is_valid_codec_name(value) => request.subtitle_codec = owned(),
        31 if is_video => request.require_non_anamorphic = is_true(value),
        32 if is_video => request.deinterlace = is_true(value),
        33 => request.transcode_reasons = owned(),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use jf_core::ItemId;
    use jf_media::EncodingRequest;
    use uuid::Uuid;

    use super::RequestKind;
    use super::apply;

    #[test]
    fn audio_requests_skip_the_video_values() {
        let legacy = ";dev;src;true;h264;aac;1;2;3000;128";
        let mut video = EncodingRequest::new(ItemId::from_uuid(Uuid::from_u128(1)));
        let mut audio = video.clone();
        apply(&mut video, legacy, RequestKind::Video).expect("numbers");
        apply(&mut audio, legacy, RequestKind::Audio).expect("numbers");
        assert_eq!(
            (video.video_codec.as_deref(), video.video_bit_rate),
            (Some("h264"), Some(3000))
        );
        assert_eq!((audio.video_codec, audio.video_bit_rate), (None, None));
        assert_eq!(
            (audio.audio_codec.as_deref(), audio.audio_bit_rate),
            (Some("aac"), Some(128))
        );
    }
}
