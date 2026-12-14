//! Lyrics (`LyricsController`, Phase 22): a track's lyrics read from its
//! lyrics stream's file (`LyricManager.GetLyricsAsync`).

use axum::Json;
use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::routing;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::LyricCue;
use jf_core::LyricLine as ParsedLine;
use jf_core::Lyrics;
use jf_core::MediaStreamType;
use jf_model::generated::objects::LyricDto;
use jf_model::generated::objects::LyricLine;
use jf_model::generated::objects::LyricLineCue;
use jf_model::generated::objects::LyricMetadata;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::RequestAuth;
use crate::item_list;
use crate::user_checks;

pub const LYRICS_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Audio/{itemId}/Lyrics",
    endpoint: |filter| routing::on(filter, lyrics),
}];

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
