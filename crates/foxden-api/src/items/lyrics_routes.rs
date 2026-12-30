//! Lyrics (`LyricsController`, Phase 22): a track's lyrics read from its
//! lyrics stream's file (`LyricManager.GetLyricsAsync`), uploaded and
//! deleted. Media folders stay read-only (ADR 0023): uploads go to the
//! track's metadata folder; lyrics files there are deleted, others
//! hidden, and either stays hidden so a scan neither finds it nor writes
//! the tags' lyrics again. The stored lyrics stream changes at once
//! (Jellyfin queues a refresh; ours would apply the tags again).

use std::path::Path;
use std::path::PathBuf;

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LyricCue;
use foxden_core::LyricLine as ParsedLine;
use foxden_core::Lyrics;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::ServerPaths;
use foxden_db::ItemMedia;
use foxden_model::generated::objects::LyricDto;
use foxden_model::generated::objects::LyricLine;
use foxden_model::generated::objects::LyricLineCue;
use foxden_model::generated::objects::LyricMetadata;
use foxden_model::generated::objects::RemoteLyricInfoDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::LyricManagement;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::events::server_events;
use crate::items::item_list;
use crate::items::lrclib_lyrics;
use crate::users::user_checks;

pub const LYRICS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/Lyrics",
        endpoint: |filter| routing::on(filter, lyrics),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Audio/{itemId}/Lyrics",
        endpoint: |filter| routing::on(filter, upload),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Audio/{itemId}/Lyrics",
        endpoint: |filter| routing::on(filter, delete),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Audio/{itemId}/RemoteSearch/Lyrics",
        endpoint: |filter| routing::on(filter, search_remote),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Audio/{itemId}/RemoteSearch/Lyrics/{lyricId}",
        endpoint: |filter| routing::on(filter, download_remote),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Providers/Lyrics/{lyricId}",
        endpoint: |filter| routing::on(filter, remote_lyrics),
    },
];

/// The track `raw_id` when the caller sees it (`GetItemById<Audio>`).
async fn visible_track(
    state: &AppState,
    auth: &RequestAuth,
    raw_id: &str,
) -> Result<Item, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    item_list::visible_to_request(state, auth, id)
        .await?
        .filter(|item| item.kind == ItemKind::Audio)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /Audio/{itemId}/Lyrics` (`GetLyrics`): the first lyrics stream
/// whose file parses; 404 for none. A file gone since the scan is skipped
/// (Jellyfin fails with 500).
async fn lyrics(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Json<LyricDto>, ApiError> {
    let track = visible_track(&state, &authorized.auth, &raw_id).await?;
    let lyrics = read_lyrics(&state, track.id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    Ok(Json(lyric_dto(&lyrics)))
}

/// The lyrics of the track `id`'s lyrics streams: the first that parses.
async fn read_lyrics(state: &AppState, id: ItemId) -> Result<Option<Lyrics>, ApiError> {
    let mut media = state.database.items().media_of(&[id]).await?;
    let streams = media
        .remove(&id)
        .map(|media| media.streams)
        .unwrap_or_default();
    for stream in streams {
        let Some(path) = stream
            .path
            .filter(|_| stream.kind == MediaStreamType::Lyric)
        else {
            continue;
        };
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(file = %path, %error, "cannot read a lyrics file");
                continue;
            }
        };
        let content = String::from_utf8_lossy(&bytes);
        let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
        if let Some(lyrics) = Lyrics::parse(&path, content) {
            return Ok(Some(lyrics));
        }
    }
    Ok(None)
}

/// `POST /Audio/{itemId}/Lyrics?fileName=` (`UploadLyrics`): the body,
/// read as lyrics of the file name's extension, saved as
/// `<track name>.<extension>` in the track's metadata folder in place of
/// its lyrics; the parsed lyrics. 400 for an empty body, a name without
/// extension or lyrics that do not parse.
async fn upload(
    authorized: Authorized<LyricManagement>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let file_name = params.required("fileName")?;
    let mut track = visible_track(&state, &authorized.auth, &raw_id).await?;
    if body.is_empty() {
        return user_checks::status_text(
            &negotiation,
            StatusCode::BAD_REQUEST,
            "No lyrics uploaded",
        );
    }
    let format = Path::new(file_name)
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned())
        .unwrap_or_default();
    if format.is_empty() {
        return user_checks::status_text(
            &negotiation,
            StatusCode::BAD_REQUEST,
            "Extension is required on filename",
        );
    }
    let saved = save_lyrics(&state, &mut track, &format, &body).await?;
    Ok(match saved {
        Some(lyrics) => Json(lyric_dto(&lyrics)).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    })
}

/// Saves `content` as the track's lyrics in `format` (`SaveLyricAsync`),
/// replacing its lyrics; the parsed lyrics, or `None` (nothing saved)
/// when they do not parse.
///
/// # Errors
/// The file cannot be written, or a query fails.
pub async fn save_lyrics(
    state: &AppState,
    track: &mut Item,
    format: &str,
    content: &[u8],
) -> Result<Option<Lyrics>, ApiError> {
    let text = String::from_utf8_lossy(content);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Some(lyrics) = Lyrics::parse(&format!("lyric.{format}"), text) else {
        return Ok(None);
    };
    let stem = track
        .path
        .as_deref()
        .and_then(|path| Path::new(path).file_stem())
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = metadata_folder(state, track.id);
    let path = folder.join(format!("{stem}.{}", format.to_lowercase()));
    let cannot_save =
        |error: std::io::Error| ApiError::Internal(format!("cannot save lyrics: {error}"));
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(cannot_save)?;
    // Written aside first: a failed write keeps the old lyrics.
    let partial = folder.join(format!("{stem}.{}.partial", format.to_lowercase()));
    if let Err(error) = tokio::fs::write(&partial, content).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(cannot_save(error));
    }
    remove_files(state, track).await?;
    tokio::fs::rename(&partial, &path)
        .await
        .map_err(cannot_save)?;
    let path = path.to_string_lossy().into_owned();
    if let Some(file) = &mut track.file {
        file.hidden_sidecars.retain(|hidden| *hidden != path);
        file.sidecar_files = vec![path.clone()];
    }
    save_track(state, track, Some(path)).await?;
    Ok(Some(lyrics))
}

/// `DELETE /Audio/{itemId}/Lyrics` (`DeleteLyrics`): 204, lyrics or not.
async fn delete(
    authorized: Authorized<LyricManagement>,
    State(state): State<AppState>,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<StatusCode, ApiError> {
    let mut track = visible_track(&state, &authorized.auth, &raw_id).await?;
    remove_files(&state, &mut track).await?;
    save_track(&state, &track, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /Audio/{itemId}/RemoteSearch/Lyrics` (`SearchRemoteLyrics`).
async fn search_remote(
    authorized: Authorized<LyricManagement>,
    State(state): State<AppState>,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Json<Vec<RemoteLyricInfoDto>>, ApiError> {
    let track = visible_track(&state, &authorized.auth, &raw_id).await?;
    Ok(Json(lrclib_lyrics::search(&state, &track).await?))
}

/// `POST /Audio/{itemId}/RemoteSearch/Lyrics/{lyricId}`
/// (`DownloadRemoteLyrics`): 404 for lyrics that cannot be had.
async fn download_remote(
    authorized: Authorized<LyricManagement>,
    State(state): State<AppState>,
    RoutePath((raw_id, lyric_id)): RoutePath<(String, String)>,
) -> Result<Json<LyricDto>, ApiError> {
    let mut track = visible_track(&state, &authorized.auth, &raw_id).await?;
    lrclib_lyrics::download(&state, &mut track, &lyric_id)
        .await?
        .map(Json)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /Providers/Lyrics/{lyricId}` (`GetRemoteLyrics`).
async fn remote_lyrics(
    _: Authorized<LyricManagement>,
    State(state): State<AppState>,
    RoutePath(lyric_id): RoutePath<String>,
) -> Result<Json<LyricDto>, ApiError> {
    lrclib_lyrics::preview(&state, &lyric_id)
        .await
        .map(Json)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `<metadata>/library/<id[..2]>/<id>` (`GetInternalMetadataPath`).
fn metadata_folder(state: &AppState, id: ItemId) -> PathBuf {
    ServerPaths::item_metadata_dir(&state.environment.paths.metadata_dir(), id)
}

/// Takes the track's lyrics files away (a track's matched sidecars are
/// its lyrics files): those in its metadata folder deleted, every one
/// hidden from scans.
async fn remove_files(state: &AppState, track: &mut Item) -> Result<(), ApiError> {
    let metadata = metadata_folder(state, track.id);
    let Some(file) = &mut track.file else {
        return Ok(());
    };
    for path in std::mem::take(&mut file.sidecar_files) {
        if Path::new(&path).starts_with(&metadata) {
            match tokio::fs::remove_file(&path).await {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(ApiError::Internal(error.to_string()));
                }
                _ => {}
            }
        }
        if !file.hidden_sidecars.contains(&path) {
            file.hidden_sidecars.push(path);
        }
    }
    Ok(())
}

/// Saves the track and its lyrics stream: the file at `lyrics`, numbered
/// after its other streams, or none.
async fn save_track(
    state: &AppState,
    track: &Item,
    lyrics: Option<String>,
) -> Result<(), ApiError> {
    let items = state.database.items();
    items.save(track).await?;
    let mut media = items
        .media_of(&[track.id])
        .await?
        .remove(&track.id)
        .unwrap_or_else(|| ItemMedia::new(track.id));
    media
        .streams
        .retain(|stream| stream.kind != MediaStreamType::Lyric);
    if let Some(path) = lyrics {
        let index = media
            .streams
            .iter()
            .map(|stream| stream.index + 1)
            .max()
            .unwrap_or(0);
        let mut stream = MediaStream::new(index, MediaStreamType::Lyric);
        stream.path = Some(path);
        media.streams.push(stream);
    }
    items.save_media(&[&media]).await?;
    server_events::item_updated(state, track);
    Ok(())
}

/// `LyricDto`: Jellyfin's own parsers leave the metadata empty.
#[must_use]
pub fn lyric_dto(lyrics: &Lyrics) -> LyricDto {
    let mut lines = Vec::with_capacity(lyrics.lines.len());
    for line in &lyrics.lines {
        lines.push(lyric_line(line));
    }
    LyricDto {
        lyrics: lines,
        metadata: LyricMetadata::default(),
    }
}

fn lyric_line(line: &ParsedLine) -> LyricLine {
    LyricLine {
        text: line.text.clone(),
        start: line.start,
        cues: line
            .cues
            .as_ref()
            .map(|cues| cues.iter().map(lyric_cue).collect()),
    }
}

fn lyric_cue(cue: &LyricCue) -> LyricLineCue {
    LyricLineCue {
        position: cue.position,
        end_position: cue.end_position,
        start: cue.start,
        end: cue.end,
    }
}
