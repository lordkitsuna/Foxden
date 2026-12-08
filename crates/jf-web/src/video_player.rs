//! `VideoPlayer`: an island around a `<video>` element playing a file as
//! is, resuming where the user stopped and reporting playback to the
//! server as Jellyfin clients do (start, progress every 10 s and on
//! pause, stop). Choosing direct play or HLS by a device profile comes in
//! P15.9; the prototype streams the file.

use leptos::ev;
use leptos::html::Video;
use leptos::prelude::*;
use leptos::serde_json::json;
use web_sys::Headers;
use web_sys::RequestInit;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsValue;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Seconds between progress reports while playing.
const REPORT_INTERVAL: f64 = 10.0;

/// What the player needs from the page.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackTarget {
    pub item_id: String,
    pub stream_url: String,
    pub play_session_id: String,
    /// The `Authorization` header (with the token) for the reports.
    pub authorization: String,
    /// Where to resume, in ticks.
    pub start_ticks: i64,
}

/// The video and its playback reports.
#[island]
pub fn VideoPlayer(target: PlaybackTarget) -> impl IntoView {
    let video = NodeRef::<Video>::new();
    let started = StoredValue::new(false);
    let last_report = StoredValue::new(f64::NEG_INFINITY);
    let target = StoredValue::new(target);
    let position = move || {
        video
            .get_untracked()
            .map_or(0.0, |element| element.current_time())
    };
    let report = move |event: PlaybackEvent| {
        last_report.set_value(position());
        target.with_value(|target| send_report(target, event, position()));
    };
    let resume = move |_| seek_to(video, target.with_value(|target| target.start_ticks));
    let on_play = move |_| {
        if started.get_value() {
            report(PlaybackEvent::Progress { paused: false });
        } else {
            started.set_value(true);
            report(PlaybackEvent::Start);
        }
    };
    let on_time = move |_| {
        if started.get_value() && position() - last_report.get_value() >= REPORT_INTERVAL {
            report(PlaybackEvent::Progress { paused: false });
        }
    };
    let stop = move || {
        if started.get_value() {
            started.set_value(false);
            report(PlaybackEvent::Stop);
        }
    };
    let leave = window_event_listener(ev::pagehide, move |_| stop());
    on_cleanup(move || leave.remove());
    view! {
        <video
            class="player"
            node_ref=video
            data-href=target.with_value(|target| format!("web/item/{}", target.item_id))
            src=target.with_value(|target| target.stream_url.clone())
            controls=true
            preload="metadata"
            on:loadedmetadata=resume
            on:play=on_play
            on:pause=move |_| report(PlaybackEvent::Progress { paused: true })
            on:timeupdate=on_time
            on:ended=move |_| stop()
        ></video>
    }
}

/// Moves `video` to `start_ticks` (the resume position), when there is one.
fn seek_to(video: NodeRef<Video>, start_ticks: i64) {
    if let Some(element) = video.get_untracked()
        && start_ticks > 0
    {
        #[expect(
            clippy::cast_precision_loss,
            reason = "positions are far below 2^52 ticks"
        )]
        element.set_current_time(start_ticks as f64 / TICKS_PER_SECOND);
    }
}

/// A playback report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackEvent {
    Start,
    Progress { paused: bool },
    Stop,
}

/// Posts the report (keep-alive, so a stop survives leaving the page).
fn send_report(target: &PlaybackTarget, event: PlaybackEvent, position_seconds: f64) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "positions are far below 2^63 ticks"
    )]
    let position_ticks = (position_seconds * TICKS_PER_SECOND) as i64;
    let (path, paused) = match event {
        PlaybackEvent::Start => ("Sessions/Playing", false),
        PlaybackEvent::Progress { paused } => ("Sessions/Playing/Progress", paused),
        PlaybackEvent::Stop => ("Sessions/Playing/Stopped", false),
    };
    let body = json!({
        "ItemId": target.item_id,
        "MediaSourceId": target.item_id,
        "PlaySessionId": target.play_session_id,
        "PositionTicks": position_ticks,
        "IsPaused": paused,
        "CanSeek": true,
        "PlayMethod": "DirectStream",
    });
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(headers) = Headers::new() else {
        return;
    };
    let headers_set = headers
        .set("Authorization", &target.authorization)
        .and_then(|()| headers.set("Content-Type", "application/json"));
    if headers_set.is_err() {
        return;
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&body.to_string()));
    // `keepalive` has no web-sys setter.
    if Reflect::set(&init, &JsValue::from_str("keepalive"), &JsValue::TRUE).is_err() {
        return;
    }
    // A lost report is not worth an error: the next one carries on.
    drop(window.fetch_with_str_and_init(path, &init));
}
