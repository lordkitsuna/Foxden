//! `SubtitleController`'s stream routes: `Stream.{format}` (with and
//! without a start position in the path) and `subtitles.m3u8`.
//!
//! The stream routes are anonymous, as in Jellyfin (ADR 0020 notes); with
//! a token, the item must be one its user may see. Embedded text tracks
//! and `.mks` tracks come from the subtitle cache, extracted when missing
//! or stale (`SubtitleExtractions`); other sidecars are read as they are,
//! text re-encoded to UTF-8 (ADR 0022); embedded image tracks come with
//! P11.5d. Jellyfin's empty-format branch (`PhysicalFile`) cannot be
//! reached: the route needs a format and an empty query value is none.

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::MediaStreamType;
use foxden_core::mime_types;
use foxden_core::ticks;
use foxden_media::MediaSource;
use foxden_media::file_position;
use foxden_media::subtitles::SubtitleConversion;
use foxden_media::subtitles::extracted_format::ExtractedFormat;
use foxden_media::subtitles::subtitle_extraction;
use foxden_media::subtitles::subtitle_parser;
use foxden_media::subtitles::text_encoding;
use foxden_model::JfGuid;
use foxden_providers::BodyLimit;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::RequestAuth;
use crate::http::file_response;
use crate::images::image_routes;
use crate::items::item_list;
use crate::playback::media_info_routes;
use crate::playback::static_stream;
use crate::playback::static_stream::SourceChoice;
use crate::rustpiped::rustpiped_routes;
use crate::subtitles::converted_subtitles::ConvertedKey;
use crate::subtitles::converted_subtitles::FileStamp;
use crate::subtitles::subtitle_extractions::CacheTarget;
use crate::users::user_checks;

pub const SUBTITLE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/Stream.{routeFormat}",
        endpoint: |filter| routing::on(filter, subtitle),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/{routeStartPositionTicks}/Stream.{routeFormat}",
        endpoint: |filter| routing::on(filter, subtitle_with_ticks),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/{mediaSourceId}/Subtitles/{index}/subtitles.m3u8",
        endpoint: |filter| routing::on(filter, subtitle_playlist),
    },
];

/// A `GetSubtitle` request, the obsolete query values applied over the
/// route's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SubtitleRequest {
    item_id: Uuid,
    media_source_id: String,
    index: i32,
    conversion: SubtitleConversion,
}

/// The route's values of a stream request.
struct RouteValues {
    item_id: String,
    media_source_id: String,
    index: String,
    format: String,
}

impl SubtitleRequest {
    /// `GetSubtitle`'s arguments: `route` and the query, with
    /// `start_ticks` when the path gives one (the query's still wins).
    fn read(
        route: RouteValues,
        params: &QueryParams,
        route_start_ticks: Option<i64>,
    ) -> Result<Self, ApiError> {
        let route_item = user_checks::route_guid("routeItemId", &route.item_id)?;
        let route_index = image_routes::route_number::<i32>("routeIndex", &route.index)?;
        let text = |name: &str| params.get(name).filter(|value| !value.is_empty());
        let item_id = params
            .optional::<JfGuid>("itemId")?
            .map_or(route_item, JfGuid::into_uuid);
        let mut format = text("format").unwrap_or(&route.format).to_owned();
        if format.eq_ignore_ascii_case("js") {
            "json".clone_into(&mut format);
        }
        let start_ticks = params.optional::<i64>("startPositionTicks")?;
        Ok(Self {
            item_id,
            media_source_id: text("mediaSourceId")
                .unwrap_or(&route.media_source_id)
                .to_owned(),
            index: params.optional::<i32>("index")?.unwrap_or(route_index),
            conversion: SubtitleConversion {
                format,
                start_ticks: start_ticks.or(route_start_ticks).unwrap_or(0),
                end_ticks: params.optional::<i64>("endPositionTicks")?.unwrap_or(0),
                preserve_timestamps: params.optional_bool("copyTimestamps")?.unwrap_or(false),
                add_vtt_time_map: params.optional_bool("addVttTimeMap")?.unwrap_or(false),
            },
        })
    }
}

/// `GET .../Subtitles/{routeIndex}/Stream.{routeFormat}` (`GetSubtitle`).
async fn subtitle(
    State(state): State<AppState>,
    auth: RequestAuth,
    params: QueryParams,
    RoutePath((item_id, media_source_id, index, format)): RoutePath<(
        String,
        String,
        String,
        String,
    )>,
) -> Result<Response, ApiError> {
    let route = RouteValues {
        item_id,
        media_source_id,
        index,
        format,
    };
    let request = SubtitleRequest::read(route, &params, None)?;
    serve(&state, &auth, request).await
}

/// `GET .../Subtitles/{routeIndex}/{routeStartPositionTicks}/Stream.{routeFormat}`
/// (`GetSubtitleWithTicks`).
async fn subtitle_with_ticks(
    State(state): State<AppState>,
    auth: RequestAuth,
    params: QueryParams,
    RoutePath((item_id, media_source_id, index, ticks, format)): RoutePath<(
        String,
        String,
        String,
        String,
        String,
    )>,
) -> Result<Response, ApiError> {
    let start = image_routes::route_number::<i64>("routeStartPositionTicks", &ticks)?;
    let route = RouteValues {
        item_id,
        media_source_id,
        index,
        format,
    };
    let request = SubtitleRequest::read(route, &params, Some(start))?;
    serve(&state, &auth, request).await
}

/// `GetSubtitle` after its arguments: `SubtitleEncoder.GetSubtitles`.
async fn serve(
    state: &AppState,
    auth: &RequestAuth,
    request: SubtitleRequest,
) -> Result<Response, ApiError> {
    // Jellyfin's `ArgumentNullException` for an unknown item.
    let item = item_list::visible_to_request(state, auth, ItemId::from_uuid(request.item_id))
        .await?
        .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let choice = SourceChoice {
        media_source_id: Some(&request.media_source_id),
        live_stream_id: None,
    };
    let source = static_stream::source_of(state, &item, choice).await?;
    let track = readable_track(state, &source, request.index).await?;
    let conversion = request.conversion;
    let content_type =
        mime_types::mime_type_or_octet_stream(&format!("file.{}", conversion.format)).into_owned();
    let converted = match track {
        TrackFile::Fetched { bytes, format } => convert(conversion, bytes, format).await?,
        TrackFile::Local(local) => converted_local(state, local, conversion).await?,
    };
    // The cues come from a media file: a browser opening the answer
    // must not take it for a page of the server's origin.
    let mut response = file_response::content(converted, &content_type)?;
    file_response::make_inert(response.headers_mut());
    Ok(response)
}

/// Where a track's readable bytes are.
enum TrackFile {
    /// A file of the subtitle cache, or a sidecar.
    Local(LocalTrack),
    /// Bytes fetched for this request (a remote track).
    Fetched { bytes: Vec<u8>, format: String },
}

/// A track file on disk and how it reads.
struct LocalTrack {
    path: PathBuf,
    format: String,
    origin: TrackOrigin,
}

/// Which kind of local file a track is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackOrigin {
    /// The subtitle cache's (UTF-8 already).
    Cache,
    /// A sidecar text file, re-encoded to UTF-8 (ADR 0022).
    SidecarText,
    /// A PGS sidecar, read as it is.
    SidecarPicture,
}

/// The answer for a local track: the one kept for its file, stamp and
/// `conversion` (`ConvertedSubtitles`), else read and converted now and
/// kept.
async fn converted_local(
    state: &AppState,
    track: LocalTrack,
    conversion: SubtitleConversion,
) -> Result<Vec<u8>, ApiError> {
    let metadata = tokio::fs::metadata(&track.path)
        .await
        .map_err(|error| read_error(track.origin, &error))?;
    let key = FileStamp::from_metadata(&metadata).map(|stamp| ConvertedKey {
        file: track.path.clone(),
        stamp,
        conversion: conversion.clone(),
    });
    let cache = &state.media.converted_subtitles;
    if let Some(kept) = key.as_ref().and_then(|key| cache.get(key)) {
        return Ok(kept.to_vec());
    }
    let bytes = tokio::fs::read(&track.path)
        .await
        .map_err(|error| read_error(track.origin, &error))?;
    let bytes = if track.origin == TrackOrigin::SidecarText {
        tokio::task::spawn_blocking(move || text_encoding::to_utf8(bytes))
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?
    } else {
        bytes
    };
    let converted = convert(conversion, bytes, track.format).await?;
    if let Some(key) = key {
        cache.put(key, Arc::new(converted.clone()));
    }
    Ok(converted)
}

/// `bytes` in `input_format` converted as asked, on a blocking thread.
///
/// # Errors
/// The track cannot be parsed or written in the format (400).
async fn convert(
    conversion: SubtitleConversion,
    bytes: Vec<u8>,
    input_format: String,
) -> Result<Vec<u8>, ApiError> {
    tokio::task::spawn_blocking(move || conversion.apply(bytes, &input_format))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?
        .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))
}

/// A local track file that cannot be read: a missing sidecar is
/// Jellyfin's `FileNotFoundException` (404).
fn read_error(origin: TrackOrigin, error: &io::Error) -> ApiError {
    if origin != TrackOrigin::Cache && error.kind() == io::ErrorKind::NotFound {
        ApiError::Exception(StatusCode::NOT_FOUND)
    } else {
        ApiError::Internal(error.to_string())
    }
}

/// `GetReadableFile` for stream `index` of `source`: where its bytes are
/// and their format. Embedded tracks and `.mks` tracks come from the
/// subtitle cache; other sidecars are read as they are
/// (`GetSubtitleStream`).
async fn readable_track(
    state: &AppState,
    source: &MediaSource,
    index: i32,
) -> Result<TrackFile, ApiError> {
    // Jellyfin's `First` fails (500); the stream is simply not there.
    let stream = source
        .streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Subtitle && stream.index == index)
        .ok_or(ApiError::Exception(StatusCode::NOT_FOUND))?;
    let codec = stream.codec.as_deref().unwrap_or_default();
    let target = match CacheTarget::of(source, stream) {
        Some(target) => target,
        None => match stream.path.as_deref().filter(|_| stream.is_external) {
            Some(path) if path.starts_with("http://") || path.starts_with("https://") => {
                let (bytes, format) = remote_track(state, path).await?;
                return Ok(TrackFile::Fetched { bytes, format });
            }
            Some(path) => return sidecar_file(path).map(TrackFile::Local),
            None => return Err(ApiError::Internal("the source has no path".to_owned())),
        },
    };
    let is_image = subtitle_extraction::supports_image(codec);
    if !is_image && !subtitle_extraction::supports(codec) {
        // DVD and DVB subtitles: Jellyfin extracts nothing for them either
        // (only text and PGS tracks are extractable), and this request
        // fails there too.
        return Err(ApiError::Internal(format!(
            "{codec} subtitles are not extracted natively"
        )));
    }
    let cache = state
        .media
        .subtitle_extractions
        .current_cache(target.id, &target.file, is_image)
        .await?;
    let format = ExtractedFormat::for_codec(codec);
    // The cache names tracks by their position in their file (the probe's
    // index), not by the source's numbering, which counts sidecars first.
    let position = file_position::file_position(&source.streams, index)
        .ok_or_else(|| ApiError::Internal(format!("stream {index} has no file position")))?;
    Ok(TrackFile::Local(LocalTrack {
        path: cache.track_path(position, format),
        format: format.format().to_owned(),
        origin: TrackOrigin::Cache,
    }))
}

/// A remote WebVTT track (a rustpiped video's, P20.9e), fetched as
/// asked for: its address does not last. Only from rustpiped's own
/// address (the shared client follows no redirect away from it).
async fn remote_track(state: &AppState, address: &str) -> Result<(Vec<u8>, String), ApiError> {
    const MAX_BYTES: usize = 8 * 1024 * 1024;
    let failed = |error: &dyn std::fmt::Display| {
        tracing::warn!(%error, "a remote subtitle track cannot be fetched");
        ApiError::Exception(StatusCode::BAD_GATEWAY)
    };
    let Some(url) = rustpiped_routes::origin(state).and_then(|origin| origin.own_url(address))
    else {
        return Err(failed(&"the track is not on rustpiped's address"));
    };
    let response = state
        .rustpiped
        .http
        .get(url)
        .send()
        .await
        .map_err(|error| failed(&error.without_url()))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let mut response = response
        .error_for_status()
        .map_err(|error| failed(&error.without_url()))?;
    let bytes = BodyLimit::new(MAX_BYTES)
        .read(&mut response)
        .await
        .map_err(|error| failed(&error))?;
    Ok((bytes, "vtt".to_owned()))
}

/// A sidecar file as `GetReadableFile` and `GetSubtitleStream` read it:
/// PGS as it is (`pgssub`); a text format the parser reads re-encoded to
/// UTF-8 (ADR 0022), its format the extension.
fn sidecar_file(path: &str) -> Result<LocalTrack, ApiError> {
    let format = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_owned();
    let is_pgs = format.to_ascii_lowercase().contains("pgs") || format.eq_ignore_ascii_case("sup");
    if !is_pgs && !subtitle_parser::supports_extension(&format) {
        // Jellyfin converts these with ffmpeg (`ConvertTextSubtitleToSrt`).
        return Err(ApiError::Internal(format!(
            ".{format} subtitles need ffmpeg, which arrives with Phase 12"
        )));
    }
    let (format, origin) = if is_pgs {
        ("pgssub".to_owned(), TrackOrigin::SidecarPicture)
    } else {
        (format, TrackOrigin::SidecarText)
    };
    Ok(LocalTrack {
        path: PathBuf::from(path),
        format,
        origin,
    })
}

/// `GET /Videos/{itemId}/{mediaSourceId}/Subtitles/{index}/subtitles.m3u8`
/// (`GetSubtitlePlaylist`): segments of `segmentLength` seconds over the
/// run time, each a WebVTT request with the time map.
async fn subtitle_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath((raw_item, media_source_id, raw_index)): RoutePath<(String, String, String)>,
) -> Result<Response, ApiError> {
    let item_id = user_checks::route_guid("itemId", &raw_item)?;
    image_routes::route_number::<i32>("index", &raw_index)?;
    let raw_length = params.required("segmentLength")?;
    let segment_length = raw_length.trim().parse::<i32>().map_err(|_| {
        ApiError::Validation(vec![(
            "segmentLength".to_owned(),
            vec![format!("The value '{raw_length}' is not valid.")],
        )])
    })?;
    let info = &authorized.auth.info;
    let (_, item) = media_info_routes::user_and_item(&state, info, None, Some(item_id)).await?;
    if !item.kind.is_video() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let choice = SourceChoice {
        media_source_id: Some(&media_source_id),
        live_stream_id: None,
    };
    let source = static_stream::source_of(&state, &item, choice).await?;
    let runtime = source.run_time_ticks.unwrap_or(-1);
    let segment_ticks = i64::from(segment_length) * ticks::PER_SECOND;
    if runtime <= 0 || segment_ticks <= 0 {
        // Jellyfin's `ArgumentException`s.
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let token = info.token.as_deref().unwrap_or_default();
    let playlist = playlist(runtime, segment_length, token);
    let content_type = mime_types::mime_type_or_octet_stream("playlist.m3u8");
    file_response::content(playlist.into_bytes(), &content_type)
}

/// The playlist text for `runtime` ticks in segments of `segment_length`
/// seconds.
fn playlist(runtime: i64, segment_length: i32, token: &str) -> String {
    use std::fmt::Write;

    let segment_ticks = i64::from(segment_length) * ticks::PER_SECOND;
    let mut text = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:{segment_length}\n#EXT-X-VERSION:3\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n"
    );
    let mut position = 0;
    while position < runtime {
        let length = (runtime - position).min(segment_ticks);
        #[expect(
            clippy::cast_precision_loss,
            reason = "TimeSpan.TotalSeconds divides as a double"
        )]
        let seconds = length as f64 / ticks::PER_SECOND as f64;
        let end = runtime.min(position + segment_ticks);
        let _ = writeln!(
            text,
            "#EXTINF:{seconds},\nstream.vtt?CopyTimestamps=true&AddVttTimeMap=true\
             &StartPositionTicks={position}&EndPositionTicks={end}&ApiKey={token}"
        );
        position += segment_ticks;
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

#[cfg(test)]
mod tests {

    #[test]
    fn playlist_segments() {
        assert_eq!(
            super::playlist(250_000_000, 10, "tok"),
            "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-VERSION:3\n\
             #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXTINF:10,\nstream.vtt?CopyTimestamps=true&AddVttTimeMap=true\
             &StartPositionTicks=0&EndPositionTicks=100000000&ApiKey=tok\n\
             #EXTINF:10,\nstream.vtt?CopyTimestamps=true&AddVttTimeMap=true\
             &StartPositionTicks=100000000&EndPositionTicks=200000000&ApiKey=tok\n\
             #EXTINF:5,\nstream.vtt?CopyTimestamps=true&AddVttTimeMap=true\
             &StartPositionTicks=200000000&EndPositionTicks=250000000&ApiKey=tok\n\
             #EXT-X-ENDLIST\n"
        );
        assert!(
            super::playlist(12_345_678, 30, "t").contains("#EXTINF:1.2345678,"),
            "fractions as the shortest double"
        );
    }
}
