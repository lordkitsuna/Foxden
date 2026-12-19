//! What a job burning in subtitles needs before ffmpeg starts, as
//! Jellyfin's `TranscodeManager.StartFfMpeg` and `GetTextSubtitlesFilter`
//! get it: the media's font attachments extracted into its attachment
//! folder (`ExtractAllAttachments`, done natively), and a text subtitle's
//! file: the cached track for an embedded one or a `.mks` sidecar's
//! (ADR 0021), the file itself for other sidecars, with their detected
//! character set (ADR 0022).

use std::path::Path;
use std::path::PathBuf;

use foxden_core::MediaStream;
use foxden_media::EncodingJob;
use foxden_media::attachment_extraction;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::encoding_job::TextSubtitleFile;
use foxden_media::file_position;
use foxden_media::subtitles::extracted_format::ExtractedFormat;
use foxden_media::subtitles::subtitle_extraction;
use foxden_media::subtitles::text_encoding;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::subtitles::subtitle_extractions::CacheTarget;

/// Extracts the font attachments when subtitles are burnt in, and gives
/// `job` with its burnt-in text subtitle's file found (none when nothing
/// changes).
///
/// # Errors
/// The subtitle cache cannot be brought up to date (500).
pub(crate) async fn prepare(
    state: &AppState,
    job: &EncodingJob,
) -> Result<Option<Box<EncodingJob>>, ApiError> {
    let Some(subtitle) = &job.subtitle_stream else {
        return Ok(None);
    };
    let burning = job.request.subtitle_method == SubtitleDeliveryMethod::Encode
        || job.request.always_burn_in_subtitle_when_transcoding;
    let Some(fonts) = attachment_folder(state, &job.media_source.id).filter(|_| burning) else {
        return Ok(None);
    };
    let mut sources: Vec<PathBuf> = job.media_source.path.iter().map(PathBuf::from).collect();
    if let Some(path) = subtitle.path.as_deref().filter(|_| subtitle.is_external)
        && path.to_ascii_lowercase().ends_with(".mks")
    {
        sources.push(PathBuf::from(path));
    }
    let folder = fonts.clone();
    let turn = state.media.attachment_extractions.turn(fonts.clone()).await;
    let extracted = tokio::task::spawn_blocking(move || {
        for source in sources {
            if let Err(error) = attachment_extraction::extract_attachments(&source, &folder) {
                tracing::warn!(%error, source = %source.display(), "cannot extract attachments");
            }
        }
    })
    .await;
    drop(turn);
    if let Err(error) = extracted {
        tracing::warn!(%error, "attachment extraction stopped");
    }
    if job.burnt_text_subtitle().is_none() {
        return Ok(None);
    }
    let file = text_file(state, job, subtitle, fonts).await?;
    let mut prepared = Box::new(job.clone());
    prepared.text_subtitle_file = file;
    Ok(Some(prepared))
}

/// `GetAttachmentFolderPath`: `<DataPath>/attachments/<2>/<id>`.
pub(crate) fn attachment_folder(state: &AppState, media_source_id: &str) -> Option<PathBuf> {
    let id = Uuid::parse_str(media_source_id)
        .ok()?
        .hyphenated()
        .to_string();
    let data = state.environment.paths.internal_data_dir();
    Some(data.join("attachments").join(&id[..2]).join(id))
}

/// `GetSubtitleFilePath` with `GetSubtitleFileCharacterSet` for sidecars
/// that name a language; none when the track cannot be extracted.
async fn text_file(
    state: &AppState,
    job: &EncodingJob,
    subtitle: &MediaStream,
    fonts: PathBuf,
) -> Result<Option<TextSubtitleFile>, ApiError> {
    let source = &job.media_source;
    let path = match CacheTarget::of(source, subtitle) {
        Some(target) => {
            let codec = subtitle.codec.as_deref().unwrap_or_default();
            if !subtitle_extraction::supports(codec) {
                tracing::warn!(codec, "this text subtitle cannot be burnt in");
                return Ok(None);
            }
            let cache = state
                .media
                .subtitle_extractions
                .current_cache(target.id, &target.file, false)
                .await?;
            let Some(position) = file_position::file_position(&source.streams, subtitle.index)
            else {
                return Ok(None);
            };
            cache.track_path(position, ExtractedFormat::for_codec(codec))
        }
        None => match subtitle.path.as_deref().filter(|_| subtitle.is_external) {
            Some(path) => PathBuf::from(path),
            None => return Ok(None),
        },
    };
    let named_language = subtitle
        .language
        .as_deref()
        .is_some_and(|language| !language.is_empty());
    let charset = if subtitle.is_external && named_language {
        detect_charset(&path).await
    } else {
        None
    };
    Ok(Some(TextSubtitleFile {
        path,
        charset,
        fonts,
    }))
}

async fn detect_charset(path: &Path) -> Option<String> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    text_encoding::character_set(&bytes, &extension).map(str::to_owned)
}
