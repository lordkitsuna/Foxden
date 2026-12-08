//! `VideoPlayer`: an island around a `<video>` element playing a file as
//! is, resuming where the user stopped and reporting playback to the
//! server as Jellyfin clients do (start, progress every 10 s and on
//! pause, stop). Choosing direct play or HLS by a device profile comes in
//! P15.9; the prototype streams the file.

use leptos::ev;
use leptos::html::Video;
use leptos::prelude::*;

use crate::browser_api::BrowserApi;
use crate::browser_api::Delivery;
use crate::playback_report::PlaybackReport;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Seconds between progress reports while playing.
const REPORT_INTERVAL: f64 = 10.0;

/// What the player needs from the page.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackTarget {
    pub item_id: String,
    pub stream_url: String,
    pub play_session_id: String,
    /// The API as the page's user, for the reports.
    pub api: BrowserApi,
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
    let report = PlaybackReport {
        item_id: target.item_id.clone(),
        media_source_id: target.item_id.clone(),
        play_session_id: target.play_session_id.clone(),
        position_ticks,
        is_paused: matches!(event, PlaybackEvent::Progress { paused: true }),
        can_seek: true,
        play_method: "DirectStream",
    };
    let api = target.api.clone();
    leptos::task::spawn_local(async move {
        let (path, delivery) = match event {
            PlaybackEvent::Start => ("Sessions/Playing", Delivery::Normal),
            PlaybackEvent::Progress { .. } => ("Sessions/Playing/Progress", Delivery::Normal),
            PlaybackEvent::Stop => ("Sessions/Playing/Stopped", Delivery::KeepAlive),
        };
        let sent = api.post_and_forget(path, &report, delivery).await;
        // A lost report is not worth an error: the next one carries on.
        drop(sent);
    });
}
