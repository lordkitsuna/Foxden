//! `HlsLoader`: plays the server's fMP4 HLS through Media Source
//! Extensions where the browser has no native HLS (ADR 0034, no hls.js).
//! It reads the master and media playlists, appends the init segment and
//! then the segments around the playing position to one `SourceBuffer`
//! (waiting for each append), keeps a bounded buffer, follows seeks,
//! retries failed fetches with a growing pause (so a dropped network
//! resumes by itself) and ends the stream after the last segment.
//! Compiled on the server too (islands are), where it never runs.

use leptos::prelude::*;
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

use crate::fmp4_codecs;
use crate::hls_playlist;
use crate::hls_playlist::MediaPlaylist;

/// Seconds buffered ahead of the playing position before fetching waits.
const AHEAD: f64 = 30.0;
/// Seconds kept behind the playing position.
const BEHIND: f64 = 20.0;
/// Milliseconds between checks while the buffer is full.
const IDLE_MS: i32 = 500;
/// The longest pause between retries of a failed fetch.
const MAX_RETRY_MS: i32 = 8_000;

/// Why the loader stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderError {
    /// The playlists or init segment were unusable.
    Stream(String),
    /// The browser refused the media.
    Media(String),
}

/// Plays `master_url` in `video` until `stopped` is set (or disposed).
///
/// # Errors
/// The stream cannot be played (bad playlists, codecs the browser
/// refuses).
pub async fn play(
    video: HtmlMediaElement,
    master_url: String,
    stopped: StoredValue<bool>,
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
    let init = fetch_bytes(&init_url, stopped).await?;
    let codecs = fmp4_codecs::codecs(&Uint8Array::new(&init).to_vec()).join(",");
    let buffer = source
        .add_source_buffer(&format!("video/mp4; codecs=\"{codecs}\""))
        .map_err(media)?;
    source.set_duration(playlist.duration());
    append(&buffer, &init).await?;
    let result = feed(&video, &source, &buffer, &playlist, stopped).await;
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
    stopped: StoredValue<bool>,
) -> Result<(), LoaderError> {
    let mut next = playlist.index_at(video.current_time());
    // The position of the seek being served: segments after a restarted
    // transcode may start a few seconds early (the keyframe before the
    // seek), so it is reached by going on in order, not by starting over.
    let mut serving_seek: Option<f64> = None;
    while !stopped.try_get_value().unwrap_or(true) {
        let position = video.current_time();
        if !video.seeking() {
            serving_seek = None;
        } else if serving_seek != Some(position) && !is_buffered(buffer, position) {
            serving_seek = Some(position);
            next = playlist.index_at(position);
        }
        skip_gap(video, buffer);
        let Some(segment) = playlist.segments.get(next) else {
            if source.ready_state() == MediaSourceReadyState::Open && !buffer.updating() {
                drop(source.end_of_stream());
            }
            sleep(IDLE_MS).await;
            continue;
        };
        if segment.start - position >= AHEAD {
            sleep(IDLE_MS).await;
            continue;
        }
        trim(buffer, position).await?;
        let bytes = fetch_bytes(&segment.url, stopped).await?;
        append(buffer, &bytes).await?;
        next += 1;
    }
    Ok(())
}

/// Whether `position` lies in a buffered range (or just before one).
fn is_buffered(buffer: &SourceBuffer, position: f64) -> bool {
    ranges(buffer)
        .iter()
        .any(|(start, end)| *start <= position + 0.3 && position < *end)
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
    let response = fetch(url).await.map_err(LoaderError::Stream)?;
    let text = JsFuture::from(response.text().map_err(media)?)
        .await
        .map_err(media)?;
    Ok(text.as_string().unwrap_or_default())
}

/// The body at `url`, retried with a growing pause until it arrives or
/// the player stops (a segment the server is still writing, a network
/// drop).
async fn fetch_bytes(url: &str, stopped: StoredValue<bool>) -> Result<ArrayBuffer, LoaderError> {
    let mut pause = 250;
    loop {
        if stopped.try_get_value().unwrap_or(true) {
            return Err(LoaderError::Stream("stopped".to_owned()));
        }
        if let Ok(response) = fetch(url).await
            && let Ok(promise) = response.array_buffer()
            && let Ok(body) = JsFuture::from(promise).await
            && let Ok(bytes) = body.dyn_into::<ArrayBuffer>()
        {
            return Ok(bytes);
        }
        sleep(pause).await;
        pause = (pause * 2).min(MAX_RETRY_MS);
    }
}

/// A successful response for `url`.
async fn fetch(url: &str) -> Result<Response, String> {
    let window = web_sys::window().ok_or_else(|| "no window".to_owned())?;
    let answer = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|error| format!("{error:?}"))?;
    let response: Response = answer.dyn_into().map_err(|error| format!("{error:?}"))?;
    if response.ok() {
        Ok(response)
    } else {
        Err(format!("status {}", response.status()))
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

/// Waits `milliseconds`.
async fn sleep(milliseconds: i32) {
    let promise = Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            drop(
                window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds),
            );
        }
    });
    drop(JsFuture::from(promise).await);
}

fn media(error: JsValue) -> LoaderError {
    LoaderError::Media(format!("{error:?}"))
}
