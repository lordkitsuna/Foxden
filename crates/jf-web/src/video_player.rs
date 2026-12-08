//! `VideoPlayer`: the player island (ADR 0034). Until started it shows
//! the item's backdrop and a play button and loads nothing. Started, it
//! builds a device profile from what the browser plays, asks the server
//! how to play (`PlaybackInfo`), plays the file or the HLS transcode
//! (natively, else through our MSE loader, `hls_loader`), resumes where the user
//! stopped, and reports playback as jellyfin-web does (start, progress
//! every 10 s and on pause, stop, the transcode ended).

use leptos::ev;
use leptos::html::Video;
use leptos::prelude::*;
use web_sys::HtmlMediaElement;

use crate::browser_api::BrowserApi;
use crate::browser_api::Delivery;
use crate::device_profile::DeviceProfile;
use crate::hls_loader;
use crate::media_support::MediaSupport;
use crate::playback_info::PlayMethod;
use crate::playback_info::PlaybackInfoAnswer;
use crate::playback_info::PlaybackInfoRequest;
use crate::playback_info::PlaybackPlan;
use crate::playback_info::StreamCaller;
use crate::playback_report::PlaybackReport;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Seconds between progress reports while playing.
const REPORT_INTERVAL: f64 = 10.0;

/// What the player needs from the page.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackTarget {
    pub item_id: String,
    /// The API as the page's user, for `PlaybackInfo` and the reports.
    pub api: BrowserApi,
    /// Where to resume, in ticks.
    pub start_ticks: i64,
    /// The browser's device id and token, for the stream addresses.
    pub device_id: String,
    pub api_key: String,
    /// The backdrop shown before playback.
    pub poster: Option<String>,
    pub labels: PlayerLabels,
}

/// The player's words, in the page's language.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlayerLabels {
    pub play: String,
    /// No delivery the browser can play.
    pub no_stream: String,
    /// The server could not be asked.
    pub failed: String,
}

/// Where the player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayerState {
    Idle,
    Loading,
    Ready,
    NoStream,
    Failed,
}

/// The player.
#[island]
pub fn VideoPlayer(target: PlaybackTarget) -> impl IntoView {
    let video = NodeRef::<Video>::new();
    let state = RwSignal::new(PlayerState::Idle);
    let plan = StoredValue::new(None::<PlaybackPlan>);
    let session = PlaybackSession::new(video, plan);
    let target = StoredValue::new(target);
    // Set when the island goes: the MSE loader stops.
    let stopped = StoredValue::new(false);
    let start = move |_| start_playback(state, video, plan, target.get_value(), stopped);
    let resume = move |_| seek_to(video, target.with_value(|target| target.start_ticks));
    let leave = window_event_listener(ev::pagehide, move |_| {
        target.with_value(|target| session.stop(target));
    });
    on_cleanup(move || {
        leave.remove();
        stopped.try_set_value(true);
    });
    let labels = target.with_value(|target| target.labels.clone());
    let message = move || match state.get() {
        PlayerState::NoStream => Some(labels.no_stream.clone()),
        PlayerState::Failed => Some(labels.failed.clone()),
        _ => None,
    };
    view! {
        <div class="player-frame">
            <video
                class="player"
                node_ref=video
                data-href=target.with_value(|target| format!("web/item/{}", target.item_id))
                poster=target.with_value(|target| target.poster.clone())
                controls=move || state.get() == PlayerState::Ready
                preload="none"
                on:loadedmetadata=resume
                on:play=move |_| target.with_value(|target| session.played(target))
                on:pause=move |_| target.with_value(|target| session.report(target, PlaybackEvent::Progress { paused: true }))
                on:timeupdate=move |_| target.with_value(|target| session.tick(target))
                on:ended=move |_| target.with_value(|target| session.stop(target))
            ></video>
            <Show when=move || matches!(state.get(), PlayerState::Idle | PlayerState::Loading)>
                <button
                    class="player-start"
                    type="button"
                    data-start=""
                    aria-label=target.with_value(|target| target.labels.play.clone())
                    aria-busy=move || if state.get() == PlayerState::Loading { "true" } else { "false" }
                    on:click=start
                >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                        <path d="M8 5.5v13a1 1 0 0 0 1.53.85l10.4-6.5a1 1 0 0 0 0-1.7L9.53 4.65A1 1 0 0 0 8 5.5z" fill="currentColor"></path>
                    </svg>
                </button>
            </Show>
            {move || message().map(|text| view! { <p class="player-message" role="alert">{text}</p> })}
        </div>
    }
}

/// Asks the server how to play `target`, then plays it (once: only from
/// the idle state).
fn start_playback(
    state: RwSignal<PlayerState>,
    video: NodeRef<Video>,
    plan: StoredValue<Option<PlaybackPlan>>,
    target: PlaybackTarget,
    stopped: StoredValue<bool>,
) {
    if state.get_untracked() != PlayerState::Idle {
        return;
    }
    state.set(PlayerState::Loading);
    leptos::task::spawn_local(async move {
        let support = MediaSupport::detect();
        let use_loader = !support.native_hls || forced_loader();
        let next = match ask_server(&target, &support).await {
            Ok(Some(chosen)) if chosen.is_hls && use_loader && !support.mse_fmp4 => {
                PlayerState::NoStream
            }
            Ok(Some(chosen)) => {
                if let Some(element) = video.get_untracked() {
                    let element: HtmlMediaElement = element.into();
                    if chosen.is_hls && use_loader {
                        let url = chosen.url.clone();
                        let media = element.clone();
                        leptos::task::spawn_local(async move {
                            if let Err(error) = hls_loader::play(media, url, stopped).await {
                                leptos::logging::warn!("HLS loader stopped: {error:?}");
                            }
                        });
                    } else {
                        element.set_src(&chosen.url);
                    }
                    drop(element.play());
                }
                plan.set_value(Some(chosen));
                PlayerState::Ready
            }
            Ok(None) => PlayerState::NoStream,
            Err(()) => PlayerState::Failed,
        };
        state.set(next);
    });
}

/// Whether the page asks for our loader even where HLS is native
/// (`?mse=1`, for testing it in browsers that have both).
fn forced_loader() -> bool {
    web_sys::window()
        .and_then(|window| window.location().search().ok())
        .is_some_and(|query| query.contains("mse=1"))
}

/// Asks the server how to play `target` in this browser; `Ok(None)` when
/// nothing it offers plays here.
async fn ask_server(
    target: &PlaybackTarget,
    support: &MediaSupport,
) -> Result<Option<PlaybackPlan>, ()> {
    let request = PlaybackInfoRequest::new(DeviceProfile::for_browser(support), target.start_ticks);
    let path = format!("Items/{}/PlaybackInfo", target.item_id);
    let answer: PlaybackInfoAnswer = target.api.post_json(&path, &request).await.map_err(drop)?;
    let caller = StreamCaller {
        item_id: &target.item_id,
        device_id: &target.device_id,
        api_key: &target.api_key,
    };
    Ok(PlaybackPlan::choose(&answer, caller))
}

/// The reports of one playback.
#[derive(Debug, Clone, Copy)]
struct PlaybackSession {
    video: NodeRef<Video>,
    plan: StoredValue<Option<PlaybackPlan>>,
    started: StoredValue<bool>,
    last_report: StoredValue<f64>,
}

impl PlaybackSession {
    fn new(video: NodeRef<Video>, plan: StoredValue<Option<PlaybackPlan>>) -> Self {
        Self {
            video,
            plan,
            started: StoredValue::new(false),
            last_report: StoredValue::new(f64::NEG_INFINITY),
        }
    }

    fn position(self) -> f64 {
        self.video
            .get_untracked()
            .map_or(0.0, |element| element.current_time())
    }

    /// Playback began or went on after a pause.
    fn played(self, target: &PlaybackTarget) {
        if self.started.get_value() {
            self.report(target, PlaybackEvent::Progress { paused: false });
        } else {
            self.started.set_value(true);
            self.report(target, PlaybackEvent::Start);
        }
    }

    /// A progress report every `REPORT_INTERVAL` seconds of playback.
    fn tick(self, target: &PlaybackTarget) {
        if self.started.get_value()
            && self.position() - self.last_report.get_value() >= REPORT_INTERVAL
        {
            self.report(target, PlaybackEvent::Progress { paused: false });
        }
    }

    /// Playback ended (or the page is left): the stop report, and the
    /// transcode ended (jellyfin-web's `stopActiveEncodings`).
    fn stop(self, target: &PlaybackTarget) {
        if !self.started.get_value() {
            return;
        }
        self.started.set_value(false);
        self.report(target, PlaybackEvent::Stop);
        let Some(plan) = self.plan.get_value() else {
            return;
        };
        if plan.play_method == PlayMethod::Transcode {
            let path = format!(
                "Videos/ActiveEncodings?deviceId={}&playSessionId={}",
                target.device_id, plan.play_session_id
            );
            let api = target.api.clone();
            leptos::task::spawn_local(async move {
                drop(api.delete(&path, Delivery::KeepAlive).await);
            });
        }
    }

    fn report(self, target: &PlaybackTarget, event: PlaybackEvent) {
        let Some(plan) = self.plan.get_value() else {
            return;
        };
        let position = self.position();
        self.last_report.set_value(position);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "positions are far below 2^63 ticks"
        )]
        let position_ticks = (position * TICKS_PER_SECOND) as i64;
        let report = PlaybackReport {
            item_id: target.item_id.clone(),
            media_source_id: plan.media_source_id.clone(),
            play_session_id: plan.play_session_id.clone(),
            position_ticks,
            is_paused: matches!(event, PlaybackEvent::Progress { paused: true }),
            can_seek: true,
            play_method: plan.play_method.as_str(),
            audio_stream_index: plan.audio_stream_index,
            subtitle_stream_index: plan.subtitle_stream_index,
        };
        let api = target.api.clone();
        leptos::task::spawn_local(async move {
            let (path, delivery) = match event {
                PlaybackEvent::Start => ("Sessions/Playing", Delivery::Normal),
                PlaybackEvent::Progress { .. } => ("Sessions/Playing/Progress", Delivery::Normal),
                PlaybackEvent::Stop => ("Sessions/Playing/Stopped", Delivery::KeepAlive),
            };
            // A lost report is not worth an error: the next one carries on.
            drop(api.post_and_forget(path, &report, delivery).await);
        });
    }
}

/// Moves `video` to `start_ticks` (the resume position), when there is one.
fn seek_to(video: NodeRef<Video>, start_ticks: i64) {
    if let Some(element) = video.get_untracked()
        && start_ticks > 0
        && element.current_time() == 0.0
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
