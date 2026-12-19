//! Remote lyrics from LRCLIB (P22d, ADR 0067): the one lyrics provider,
//! as Jellyfin's LRCLIB plugin offers it through `LyricManager`. A
//! library uses it only when its options enable it (`DisabledLyricFetchers`
//! lists it by default).
//!
//! Remote ids are `<provider id>_<LRCLIB id>_<synced|plain>`, the provider
//! id being Jellyfin's (`GetMD5` of the lowercased name, `N` format). A
//! record gives up to two results, synced lyrics first.

use foxden_core::Item;
use foxden_core::LibraryOptions;
use foxden_core::Lyrics;
use foxden_model::generated::objects::LyricDto;
use foxden_model::generated::objects::LyricMetadata;
use foxden_model::generated::objects::RemoteLyricInfoDto;
use foxden_providers::LRCLIB_NAME;
use foxden_providers::LrcLibError;
use foxden_providers::LrcLibQuery;
use foxden_providers::LrcLibRecord;

use crate::ApiError;
use crate::AppState;
use crate::items::lyrics_routes;

/// Ticks in a second.
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// Which text of a record a result is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Synced,
    Plain,
}

impl Kind {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Synced => "synced",
            Self::Plain => "plain",
        }
    }

    /// The lyrics format (`LyricResponse.Format`).
    const fn format(self) -> &'static str {
        match self {
            Self::Synced => "lrc",
            Self::Plain => "txt",
        }
    }

    fn text(self, record: &LrcLibRecord) -> Option<&str> {
        let text = match self {
            Self::Synced => record.synced_lyrics.as_deref(),
            Self::Plain => record.plain_lyrics.as_deref(),
        };
        text.filter(|text| !text.is_empty())
    }
}

/// Jellyfin's id of the provider (`LyricManager.GetProviderId`).
fn provider_id() -> String {
    foxden_core::md5_guid(&LRCLIB_NAME.to_lowercase())
        .simple()
        .to_string()
}

/// Whether `options` let LRCLIB look up the library's tracks.
#[must_use]
pub fn is_enabled(options: &LibraryOptions) -> bool {
    !options
        .disabled_lyric_fetchers
        .iter()
        .any(|name| name.eq_ignore_ascii_case(LRCLIB_NAME))
}

/// Whether the library of `track` uses LRCLIB.
async fn enabled_for(state: &AppState, track: &Item) -> Result<bool, ApiError> {
    let Some(library) = track.links.top_parent_id else {
        return Ok(false);
    };
    let library = state.database.libraries().get(library).await?;
    Ok(library.is_some_and(|library| is_enabled(&library.options)))
}

/// `GET /Audio/{itemId}/RemoteSearch/Lyrics`: LRCLIB's records like the
/// track, when its library uses LRCLIB (Jellyfin asks every provider;
/// LRCLIB is opt-in here). A failed search is no result.
///
/// # Errors
/// A query fails.
pub async fn search(state: &AppState, track: &Item) -> Result<Vec<RemoteLyricInfoDto>, ApiError> {
    if !enabled_for(state, track).await? {
        return Ok(Vec::new());
    }
    let artists = if track.values.artists.is_empty() {
        &track.values.album_artists
    } else {
        &track.values.artists
    };
    let artist = artists.join(", ");
    let album = track
        .audio
        .as_ref()
        .and_then(|audio| audio.album.as_deref());
    if track.names.name.is_empty() || artist.is_empty() {
        return Ok(Vec::new());
    }
    let query = LrcLibQuery {
        track: &track.names.name,
        artist: &artist,
        album: album.filter(|album| !album.is_empty()),
        duration: None,
    };
    let records = match state.lrclib.search(&query).await {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(item = %track.id, %error, "LRCLIB search failed");
            return Ok(Vec::new());
        }
    };
    let mut results = Vec::new();
    for kind in [Kind::Synced, Kind::Plain] {
        for record in &records {
            if let Some(result) = remote_info(record, kind) {
                results.push(result);
            }
        }
    }
    Ok(results)
}

/// One result of a record, if it has that text and it parses.
fn remote_info(record: &LrcLibRecord, kind: Kind) -> Option<RemoteLyricInfoDto> {
    let lyrics = parse(record, kind)?;
    let mut dto = lyrics_routes::lyric_dto(&lyrics);
    dto.metadata = LyricMetadata {
        artist: record.artist_name.clone(),
        album: record.album_name.clone(),
        title: record.track_name.clone(),
        length: record
            .duration
            .map(|seconds| (seconds * TICKS_PER_SECOND).round() as i64),
        is_synced: Some(kind == Kind::Synced),
        ..LyricMetadata::default()
    };
    Some(RemoteLyricInfoDto {
        id: format!("{}_{}_{}", provider_id(), record.id, kind.suffix()),
        provider_name: LRCLIB_NAME.to_owned(),
        lyrics: dto,
    })
}

fn parse(record: &LrcLibRecord, kind: Kind) -> Option<Lyrics> {
    let text = kind.text(record)?;
    Lyrics::parse(&format!("lyric.{}", kind.format()), text)
}

/// What a remote id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteId {
    record: i64,
    kind: Kind,
}

/// Lyrics as LRCLIB has them.
#[derive(Debug)]
struct RemoteText {
    kind: Kind,
    text: String,
}

/// The record and text a remote id names; `None` for another provider's
/// id or a malformed one.
fn parse_id(id: &str) -> Option<RemoteId> {
    let (provider, rest) = id.split_once('_')?;
    if provider != provider_id() {
        return None;
    }
    let (record, suffix) = rest.split_once('_')?;
    let kind = match suffix {
        "synced" => Kind::Synced,
        "plain" => Kind::Plain,
        _ => return None,
    };
    Some(RemoteId {
        record: record.parse().ok()?,
        kind,
    })
}

/// The lyrics a remote id names, as LRCLIB has them now, with their
/// format; `None` when there are none (or LRCLIB fails: Jellyfin's
/// `ResourceNotFoundException`).
async fn fetch(state: &AppState, id: &str) -> Option<RemoteText> {
    let RemoteId { record, kind } = parse_id(id)?;
    match state.lrclib.record(record).await {
        Ok(record) => {
            let record = record?;
            Some(RemoteText {
                kind,
                text: kind.text(&record)?.to_owned(),
            })
        }
        Err(error) => {
            tracing::warn!(%error, "LRCLIB lyrics cannot be read");
            None
        }
    }
}

/// `GET /Providers/Lyrics/{lyricId}`: the lyrics, parsed, without
/// metadata.
pub async fn preview(state: &AppState, id: &str) -> Option<LyricDto> {
    let remote = fetch(state, id).await?;
    let lyrics = Lyrics::parse(&format!("lyric.{}", remote.kind.format()), &remote.text)?;
    Some(lyrics_routes::lyric_dto(&lyrics))
}

/// `POST /Audio/{itemId}/RemoteSearch/Lyrics/{lyricId}`: the lyrics saved
/// as the track's (`DownloadLyricsAsync`); `None` when there are none.
///
/// # Errors
/// The file cannot be written, or a query fails.
pub async fn download(
    state: &AppState,
    track: &mut Item,
    id: &str,
) -> Result<Option<LyricDto>, ApiError> {
    let Some(remote) = fetch(state, id).await else {
        return Ok(None);
    };
    let format = remote.kind.format();
    let saved = lyrics_routes::save_lyrics(state, track, format, remote.text.as_bytes()).await?;
    Ok(saved.map(|lyrics| lyrics_routes::lyric_dto(&lyrics)))
}

/// How a lookup by exact match ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// Lyrics were found and saved.
    Saved,
    /// LRCLIB has none for the track.
    Missed,
    /// The track lacks what the lookup needs (title, artist, album,
    /// length).
    Unsearchable,
}

/// Why a lookup by exact match failed.
#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error(transparent)]
    Provider(#[from] LrcLibError),
    #[error("the lyrics cannot be saved: {0:?}")]
    Save(ApiError),
}

/// The track's lyrics by exact match, saved when found: the plugin's
/// strict search (title, first artist, album and length), its first
/// result (synced lyrics before plain ones), as Jellyfin's
/// "Download missing lyrics" task takes it.
///
/// # Errors
/// LRCLIB fails, or the lyrics cannot be saved.
pub async fn download_exact(state: &AppState, track: &mut Item) -> Result<Lookup, LookupError> {
    let artist = track
        .values
        .artists
        .first()
        .or_else(|| track.values.album_artists.first());
    let album = track
        .audio
        .as_ref()
        .and_then(|audio| audio.album.as_deref());
    let (Some(artist), Some(album), Some(ticks)) = (artist, album, track.run_time_ticks) else {
        return Ok(Lookup::Unsearchable);
    };
    if track.names.name.is_empty() || artist.is_empty() || album.is_empty() {
        return Ok(Lookup::Unsearchable);
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a track's length in ticks is far below 2^52"
    )]
    let seconds = ticks as f64 / TICKS_PER_SECOND;
    let query = LrcLibQuery {
        track: &track.names.name,
        artist,
        album: Some(album),
        duration: Some(seconds),
    };
    let Some(record) = state.lrclib.exact(&query).await? else {
        return Ok(Lookup::Missed);
    };
    let Some(kind) = [Kind::Synced, Kind::Plain]
        .into_iter()
        .find(|kind| parse(&record, *kind).is_some())
    else {
        return Ok(Lookup::Missed);
    };
    let text = kind.text(&record).unwrap_or_default().to_owned();
    let saved = lyrics_routes::save_lyrics(state, track, kind.format(), text.as_bytes())
        .await
        .map_err(LookupError::Save)?;
    Ok(if saved.is_some() {
        Lookup::Saved
    } else {
        Lookup::Missed
    })
}

#[cfg(test)]
mod tests {
    use super::Kind;

    #[test]
    fn ids_name_a_record_and_its_text() {
        let id = format!("{}_42_plain", super::provider_id());
        let expected = super::RemoteId {
            record: 42,
            kind: Kind::Plain,
        };
        assert_eq!(super::parse_id(&id), Some(expected));
        assert_eq!(super::parse_id("0123_42_plain"), None, "another provider");
        let bad = format!("{}_42_other", super::provider_id());
        assert_eq!(super::parse_id(&bad), None);
    }

    #[test]
    fn the_provider_id_is_jellyfins() {
        let id = super::provider_id();
        assert_eq!(id.len(), 32, "{id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }
}
