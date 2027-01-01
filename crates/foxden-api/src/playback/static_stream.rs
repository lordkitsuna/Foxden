//! The static part of `StreamingHelpers.GetStreamingState`: the item, its
//! media source, the output container and the content type of a stream
//! request that sends the file as it is.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::iter;

use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MediaType;
use foxden_core::mime_types;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::static_media_source;
use foxden_media::static_media_source::SourceItem;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::MediaBatch;
use crate::StreamRequest;
use crate::dto::media_batch;
use crate::http::file_response;
use crate::http::file_response::ServedTypes;
use crate::playback::playback_info;
use crate::rustpiped::remote_playback;
use crate::rustpiped::remote_playback::VariantLimits;

/// Which source of an item a stream request names.
#[derive(Debug, Clone, Copy)]
pub struct SourceChoice<'request> {
    pub media_source_id: Option<&'request str>,
    pub live_stream_id: Option<&'request str>,
}

/// The source a stream request streams of `item`.
///
/// # Errors
/// A live stream is named (none can be open) or the source is unknown
/// (404); the item has no source (400).
pub async fn source_of(
    state: &AppState,
    item: &Item,
    choice: SourceChoice<'_>,
) -> Result<MediaSource, ApiError> {
    if choice
        .live_stream_id
        .is_some_and(|id| !id.trim().is_empty())
    {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let batch = MediaBatch::load(state, std::slice::from_ref(item), None).await?;
    let sources = playback_info::playback_media_sources(&batch, item, None);
    let mut source = choose_source(sources, choice.media_source_id, item.id)?;
    if let Some(playlist) = remote_playback::playlist(state, item).await? {
        playlist.play_directly(&mut source, VariantLimits::default());
    }
    Ok(source)
}

/// The source a request for the file as it is sends: `source_of`'s
/// source without its streams, built from the item and its other
/// versions alone, so a player's range requests (each seek one) load no
/// stream, chapter or attachment rows.
///
/// # Errors
/// As `source_of`.
pub async fn file_source_of(
    state: &AppState,
    item: &Item,
    choice: SourceChoice<'_>,
) -> Result<MediaSource, ApiError> {
    if choice
        .live_stream_id
        .is_some_and(|id| !id.trim().is_empty())
    {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let mut sources = Vec::new();
    if media_batch::has_media_sources(item) {
        let mut versions = if item.media_type == Some(MediaType::Video) {
            state.database.items().versions_of(&[item.id]).await?
        } else {
            Vec::new()
        };
        // In the order `MediaBatch` lists them: the widest first.
        versions.sort_by_key(|version| Reverse(version.file.as_ref().and_then(|file| file.width)));
        for file_item in iter::once(item).chain(versions.iter()) {
            let source = file_source(item, file_item);
            if source.path.as_deref().is_some_and(|path| !path.is_empty()) {
                sources.push(source);
            }
        }
    }
    let mut source = choose_source(sources, choice.media_source_id, item.id)?;
    if let Some(playlist) = remote_playback::playlist(state, item).await? {
        playlist.play_directly(&mut source, VariantLimits::default());
    }
    Ok(source)
}

/// The stream-less source of `file_item` (`item` or one of its versions),
/// as `MediaBatch` builds it without a user.
fn file_source(item: &Item, file_item: &Item) -> MediaSource {
    let file = file_item.file.as_ref();
    let source_item = SourceItem {
        id: file_item.id,
        path: file_item.path.as_deref(),
        container: file.and_then(|file| file.container.as_deref()),
        size: file.and_then(|file| file.size),
        run_time_ticks: file_item.run_time_ticks,
        total_bitrate: file.and_then(|file| file.total_bitrate),
        peak_bitrate: file.and_then(|file| file.peak_bitrate),
        is_video: item.media_type == Some(MediaType::Video),
        timestamp: file.and_then(|file| file.timestamp),
        streams: &[],
    };
    static_media_source::media_source(&source_item)
}

/// Points a rustpiped video's `source` (from `source_of`) at what the
/// transcoder reads for `request`: one variant and its audio, or the
/// audio alone when not `is_video_request`.
///
/// # Errors
/// rustpiped fails.
pub async fn for_transcoder(
    state: &AppState,
    item: &Item,
    source: &mut MediaSource,
    request: &EncodingRequest,
    is_video_request: bool,
) -> Result<(), ApiError> {
    if let Some(playlist) = remote_playback::playlist(state, item).await? {
        let limits = VariantLimits::of_request(request, is_video_request);
        playlist.transcode(state, source, limits).await?;
    }
    Ok(())
}

/// The requested source: the first without an id, the one with that id
/// (case counts), or the first when the id is the item's own.
///
/// # Errors
/// No source at all (Jellyfin's `ArgumentOutOfRangeException`, 400); an
/// unknown id (404; Jellyfin fails with a 500).
pub fn choose_source(
    sources: Vec<MediaSource>,
    wanted: Option<&str>,
    item_id: ItemId,
) -> Result<MediaSource, ApiError> {
    let no_source = || ApiError::Exception(StatusCode::BAD_REQUEST);
    let Some(wanted) = wanted.filter(|wanted| !wanted.is_empty()) else {
        return sources.into_iter().next().ok_or_else(no_source);
    };
    let is_item = Uuid::parse_str(wanted).is_ok_and(|id| id == item_id.as_uuid());
    let mut first = None;
    for source in sources {
        if source.id == wanted {
            return Ok(source);
        }
        first.get_or_insert(source);
    }
    if is_item {
        return first.ok_or_else(no_source);
    }
    Err(ApiError::Exception(StatusCode::NOT_FOUND))
}

/// `StreamState.OutputContainer`: the requested container, else for a
/// static request the source's (a device profile never narrows it here).
#[must_use]
pub fn output_container(request: &StreamRequest, source: &MediaSource) -> String {
    let requested = request
        .container
        .as_deref()
        .filter(|value| !value.is_empty());
    let container = match requested {
        Some(container) => container,
        None if request.is_static => source.container.as_deref().unwrap_or_default(),
        // Phase 12: `GetOutputFileExtension` for transcodes.
        None => "",
    };
    container.trim_start_matches('.').to_owned()
}

/// The static content type: the output container's type, else the
/// file's (`application/octet-stream` when unknown), and
/// `application/octet-stream` for anything but audio and video: the
/// client names the container, and `stream.html` must not make the
/// file a page (`file_response::served_type`).
#[must_use]
pub fn content_type(container: &str, path: &str) -> Cow<'static, str> {
    let content_type = mime_types::mime_type(&format!(".{container}"))
        .unwrap_or_else(|| mime_types::mime_type_or_octet_stream(path));
    file_response::served_type(content_type, ServedTypes::Media)
}

#[cfg(test)]
mod tests {
    use crate::ApiError;
    use crate::StreamRequest;
    use axum::http::StatusCode;
    use foxden_core::ItemId;
    use foxden_media::MediaSource;
    use uuid::Uuid;

    const ITEM: Uuid = Uuid::from_u128(0xabc);

    fn source(id: &str) -> MediaSource {
        let mut source = MediaSource::new(id.to_owned());
        source.container = Some("mkv".to_owned());
        source
    }

    fn chosen(ids: &[&str], wanted: Option<&str>) -> Result<String, ApiError> {
        let sources = ids.iter().map(|id| source(id)).collect();
        super::choose_source(sources, wanted, ItemId::from_uuid(ITEM)).map(|source| source.id)
    }

    fn status(result: Result<String, ApiError>) -> StatusCode {
        match result {
            Err(ApiError::Exception(status)) => status,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sources() {
        let item = ITEM.simple().to_string();
        assert_eq!(chosen(&["a", "b"], None).expect("first"), "a");
        assert_eq!(chosen(&["a", "b"], Some("")).expect("first"), "a");
        assert_eq!(chosen(&["a", "b"], Some("b")).expect("named"), "b");
        assert_eq!(
            chosen(&["a"], Some(&item.to_uppercase())).expect("the item's"),
            "a"
        );
        assert_eq!(
            chosen(&["a"], Some(&ITEM.hyphenated().to_string())).expect("any form"),
            "a"
        );
        assert_eq!(
            status(chosen(&["a", "b"], Some("B"))),
            StatusCode::NOT_FOUND,
            "case counts"
        );
        assert_eq!(
            status(chosen(&["a"], Some(&Uuid::from_u128(1).to_string()))),
            StatusCode::NOT_FOUND
        );
        assert_eq!(status(chosen(&[], None)), StatusCode::BAD_REQUEST);
        assert_eq!(status(chosen(&[], Some(&item))), StatusCode::BAD_REQUEST);
    }

    fn request(container: Option<&str>, is_static: bool) -> StreamRequest {
        StreamRequest {
            item_id: ItemId::from_uuid(ITEM),
            container: container.map(str::to_owned),
            static_flag: is_static,
            is_static,
            media_source_id: None,
            device_id: None,
            play_session_id: None,
            live_stream_id: None,
        }
    }

    #[test]
    fn containers() {
        let source = source("a");
        assert_eq!(
            super::output_container(&request(Some(".mp4"), true), &source),
            "mp4"
        );
        assert_eq!(
            super::output_container(&request(Some(""), true), &source),
            "mkv"
        );
        assert_eq!(
            super::output_container(&request(None, true), &source),
            "mkv"
        );
        assert_eq!(super::output_container(&request(None, false), &source), "");
        assert_eq!(super::content_type("mkv", "/m/a.mp4"), "video/x-matroska");
        assert_eq!(super::content_type("", "/m/a.mp4"), "video/mp4");
        assert_eq!(
            super::content_type("qqq", "/m/a.qqq"),
            "application/octet-stream"
        );
        assert_eq!(super::content_type("mp3", "/m/a.flac"), "audio/mpeg");
        assert_eq!(super::content_type("ts", "/m/a.mkv"), "video/mp2t");
        assert_eq!(super::content_type("webm", "/m/a.mkv"), "video/webm");
        assert_eq!(super::content_type("flac", "/m/a.flac"), "audio/flac");
        for active in ["html", "htm", "svg", "xml", "js", "mpp", "xhtml"] {
            assert_eq!(
                super::content_type(active, "/m/a.mkv"),
                "application/octet-stream",
                "{active}"
            );
        }
        assert_eq!(
            super::content_type("", "/m/a.html"),
            "application/octet-stream",
            "a library file named .html"
        );
    }
}
