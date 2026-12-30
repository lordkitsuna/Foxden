//! `HlsLoader`: plays the server's fMP4 HLS through Media Source
//! Extensions where the browser has no native HLS (ADR 0034, no hls.js).
//! It reads the master and media playlists, appends the init segment and
//! then the segments around the playing position to one `SourceBuffer`
//! (waiting for each append), keeps a bounded buffer, follows seeks,
//! retries failed fetches with a growing pause (so a dropped network
//! resumes by itself, while a server that keeps answering with an error
//! fails the playback) and ends the stream after the last segment.
//! Compiled on the server too (islands are), where it never runs.

use wasm_bindgen_futures::JsFuture;
use web_sys::AddEventListenerOptions;
use web_sys::EventTarget;
use web_sys::HtmlMediaElement;
use web_sys::MediaSource;
use web_sys::MediaSourceReadyState;
use web_sys::Response;
use web_sys::SourceBuffer;
use web_sys::Url;
use web_sys::js_sys::ArrayBuffer;
use web_sys::js_sys::Promise;
use web_sys::js_sys::Uint8Array;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

use crate::browser_time;
use crate::fmp4_codecs;
use crate::hls_playlist;
use crate::hls_playlist::MediaPlaylist;

/// Seconds buffered ahead of the playing position before fetching waits.
const AHEAD: f64 = 30.0;
/// Seconds kept behind the playing position.
const BEHIND: f64 = 20.0;
/// The most a seek's data may start after the seek's position and still
/// be jumped to: the stream may start a seek at the keyframe after it
/// (ffmpeg reading an HLS source), and the video would wait at the gap.
const LATE_START: f64 = 10.0;
/// Milliseconds between checks while the buffer is full.
const IDLE_MS: i32 = 500;
/// The longest pause between retries of a failed fetch.
const MAX_RETRY_MS: i32 = 8_000;
/// Error answers to one segment before the playback fails: the server
/// opens a failed transcode again on the next request, but one that
/// fails each time would otherwise be asked for as long as the page
/// lives.
const MAX_ERROR_ANSWERS: u32 = 5;

/// Why the loader stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderError {
    /// The playlists or init segment were unusable.
    Stream(String),
    /// The browser refused the media.
    Media(String),
    /// The player moved on before the stream ended.
    Stopped,
}

/// Why a fetch failed.
enum FetchFailure {
    /// No answer: the network, or the request was refused.
    Network(String),
    /// An answer other than success.
    Status(u16),
}

impl FetchFailure {
    fn describe(&self) -> String {
        match self {
            Self::Network(error) => error.clone(),
            Self::Status(status) => format!("status {status}"),
        }
    }
}

/// Plays `master_url` in `video` while `current()` holds (the player has
/// not moved on to another stream or gone).
///
/// # Errors
/// The stream cannot be played (bad playlists, codecs the browser
/// refuses).
pub async fn play(
    video: HtmlMediaElement,
    master_url: String,
    current: impl Fn() -> bool + Copy,
) -> Result<(), LoaderError> {
    let master = fetch_text(&master_url).await?;
    let media_url = hls_playlist::first_variant(&master, &master_url)
        .ok_or_else(|| LoaderError::Stream("no variant".to_owned()))?;
    let playlist = MediaPlaylist::parse(&fetch_text(&media_url).await?, &media_url);
    let init_url = playlist
        .init_url
        .clone()
        .ok_or_else(|| LoaderError::Stream("no init segment (not fMP4)".to_owned()))?;
    let source = MediaSource::new().map_err(media)?;
    let object_url = Url::create_object_url_with_source(&source).map_err(media)?;
    video.set_src(&object_url);
    next_event(&source, "sourceopen").await;
    let init = fetch_bytes(&init_url, current).await?;
    let codecs = fmp4_codecs::codecs(&Uint8Array::new(&init).to_vec()).join(",");
    let buffer = source
        .add_source_buffer(&format!("video/mp4; codecs=\"{codecs}\""))
        .map_err(media)?;
    source.set_duration(playlist.duration());
    append(&buffer, &init).await?;
    let result = feed(&video, &source, &buffer, &playlist, current).await;
    Url::revoke_object_url(&object_url).map_err(media)?;
    result
}

/// Appends segments one after another from the playing position, at
/// most `AHEAD` seconds ahead, until stopped. A seek to a time not
/// buffered goes on from the segment the playlist places there; after
/// the last segment the stream is ended (a seek back reopens it).
async fn feed(
    video: &HtmlMediaElement,
    source: &MediaSource,
    buffer: &SourceBuffer,
    playlist: &MediaPlaylist,
    current: impl Fn() -> bool + Copy,
) -> Result<(), LoaderError> {
    let mut next = playlist.index_at(video.current_time());
    // The position of the seek being served: segments after a restarted
    // transcode may start a few seconds early (the keyframe before the
    // seek), so it is reached by going on in order, not by starting over.
    let mut serving_seek: Option<f64> = None;
    // Whether a segment was appended for the seek being served.
    let mut seek_fed = false;
    while current() {
        let position = video.current_time();
        if !video.seeking() {
            serving_seek = None;
        } else if serving_seek != Some(position) && !is_buffered(buffer, position) {
            serving_seek = Some(position);
            seek_fed = false;
            next = playlist.index_at(position);
        } else if seek_fed
            && serving_seek == Some(position)
            && let Some(start) = late_start(&ranges(buffer), position)
        {
            video.set_current_time(start + 0.01);
        }
        skip_gap(video, buffer);
        let Some(segment) = playlist.segments.get(next) else {
            if source.ready_state() == MediaSourceReadyState::Open && !buffer.updating() {
                drop(source.end_of_stream());
            }
            browser_time::sleep(IDLE_MS).await;
            continue;
        };
        if segment.start - position >= AHEAD {
            browser_time::sleep(IDLE_MS).await;
            continue;
        }
        trim(buffer, position).await?;
        let bytes = fetch_bytes(&segment.url, current).await?;
        append(buffer, &bytes).await?;
        seek_fed = serving_seek.is_some();
        next += 1;
    }
    Ok(())
}

/// Whether `position` lies in a buffered range (or just before one).
fn is_buffered(buffer: &SourceBuffer, position: f64) -> bool {
    covers(&ranges(buffer), position)
}

/// Whether `position` lies in one of `ranges` (or just before one).
fn covers(ranges: &[(f64, f64)], position: f64) -> bool {
    ranges
        .iter()
        .any(|(start, end)| *start <= position + 0.3 && position < *end)
}

/// Where the data for a seek to `position` starts, when `position` has
/// none but a buffered range starts at most `LATE_START` after it.
fn late_start(ranges: &[(f64, f64)], position: f64) -> Option<f64> {
    if covers(ranges, position) {
        return None;
    }
    ranges
        .iter()
        .map(|(start, _)| *start)
        .find(|start| *start > position && *start - position <= LATE_START)
}

/// Jumps a stalled video over a small hole between buffered ranges (the
/// audio and video of neighbouring segments need not meet exactly).
fn skip_gap(video: &HtmlMediaElement, buffer: &SourceBuffer) {
    /// `HAVE_FUTURE_DATA`: below it the video waits for data.
    const HAVE_FUTURE_DATA: u16 = 3;
    if video.seeking() || video.ready_state() >= HAVE_FUTURE_DATA {
        return;
    }
    let position = video.current_time();
    for (start, _) in ranges(buffer) {
        if start > position && start - position < 1.5 {
            video.set_current_time(start + 0.01);
            return;
        }
    }
}

/// The buffered ranges, in order.
fn ranges(buffer: &SourceBuffer) -> Vec<(f64, f64)> {
    let mut found = Vec::new();
    if let Ok(ranges) = buffer.buffered() {
        for index in 0..ranges.length() {
            if let (Ok(start), Ok(end)) = (ranges.start(index), ranges.end(index)) {
                found.push((start, end));
            }
        }
    }
    found
}

/// Removes what lies more than `BEHIND` seconds before `position`.
async fn trim(buffer: &SourceBuffer, position: f64) -> Result<(), LoaderError> {
    let Ok(ranges) = buffer.buffered() else {
        return Ok(());
    };
    if ranges.length() == 0 {
        return Ok(());
    }
    let start = ranges.start(0).unwrap_or(0.0);
    if position - start > BEHIND + 10.0 {
        buffer.remove(start, position - BEHIND).map_err(media)?;
        next_event(buffer, "updateend").await;
    }
    Ok(())
}

/// Appends `data` and waits until the buffer has taken it.
async fn append(buffer: &SourceBuffer, data: &ArrayBuffer) -> Result<(), LoaderError> {
    buffer
        .append_buffer_with_array_buffer(data)
        .map_err(media)?;
    next_event(buffer, "updateend").await;
    Ok(())
}

/// The body at `url` as text (playlists: tried once).
async fn fetch_text(url: &str) -> Result<String, LoaderError> {
    let response = fetch(url)
        .await
        .map_err(|failure| LoaderError::Stream(failure.describe()))?;
    let text = JsFuture::from(response.text().map_err(media)?)
        .await
        .map_err(media)?;
    Ok(text.as_string().unwrap_or_default())
}

/// The body at `url`, retried with a growing pause until it arrives or
/// the player stops: through a network drop for as long as it lasts, an
/// error answer `MAX_ERROR_ANSWERS` times.
async fn fetch_bytes(url: &str, current: impl Fn() -> bool) -> Result<ArrayBuffer, LoaderError> {
    let mut pause = 250;
    let mut error_answers = 0;
    loop {
        if !current() {
            return Err(LoaderError::Stopped);
        }
        match fetch(url).await {
            Ok(response) => {
                if let Ok(promise) = response.array_buffer()
                    && let Ok(body) = JsFuture::from(promise).await
                    && let Ok(bytes) = body.dyn_into::<ArrayBuffer>()
                {
                    return Ok(bytes);
                }
            }
            Err(FetchFailure::Status(status)) => {
                error_answers += 1;
                if error_answers >= MAX_ERROR_ANSWERS {
                    return Err(LoaderError::Stream(format!("{url}: status {status}")));
                }
            }
            Err(FetchFailure::Network(_)) => {}
        }
        browser_time::sleep(pause).await;
        pause = (pause * 2).min(MAX_RETRY_MS);
    }
}

/// A successful response for `url`.
async fn fetch(url: &str) -> Result<Response, FetchFailure> {
    let network = |error: JsValue| FetchFailure::Network(format!("{error:?}"));
    let window = web_sys::window().ok_or_else(|| FetchFailure::Network("no window".to_owned()))?;
    let answer = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(network)?;
    let response: Response = answer.dyn_into().map_err(network)?;
    if response.ok() {
        Ok(response)
    } else {
        Err(FetchFailure::Status(response.status()))
    }
}

/// Waits for the next `name` event on `target`.
async fn next_event(target: &EventTarget, name: &str) {
    let promise = Promise::new(&mut |resolve, _reject| {
        let options = AddEventListenerOptions::new();
        options.set_once(true);
        drop(
            target.add_event_listener_with_callback_and_add_event_listener_options(
                name, &resolve, &options,
            ),
        );
    });
    drop(JsFuture::from(promise).await);
}

fn media(error: JsValue) -> LoaderError {
    LoaderError::Media(format!("{error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seek_whose_data_starts_a_little_later_goes_there() {
        // Audio from 72.5, video from the keyframe at 76: data from 76.
        assert_eq!(late_start(&[(0.0, 6.0), (76.0, 90.0)], 72.5), Some(76.0));
    }

    #[test]
    fn a_seek_with_data_or_none_near_stays() {
        assert_eq!(late_start(&[(70.0, 90.0)], 72.5), None, "data there");
        assert_eq!(late_start(&[(90.0, 100.0)], 72.5), None, "too far");
        assert_eq!(late_start(&[(0.0, 6.0)], 72.5), None, "nothing after");
    }
}
