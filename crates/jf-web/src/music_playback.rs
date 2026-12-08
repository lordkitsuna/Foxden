//! `MusicPlayback`: the music player's state and what it does (ADR 0035):
//! the queue, one `<audio>` element, `PlaybackInfo` per track with the
//! browser's device profile (`Audio/{id}/stream.{container}` for direct
//! play), and the reports jellyfin-web sends (start, progress every 10 s
//! and on pause, stop), one play session per track.

use leptos::html::Audio;
use leptos::prelude::*;
use leptos::serde_json;
use web_sys::Element;
use web_sys::HtmlMediaElement;
use web_sys::MouseEvent;
use web_sys::Url;
use web_sys::js_sys::Function;
use web_sys::js_sys::Math;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

use crate::browser_api::Delivery;
use crate::device_profile::DeviceProfile;
use crate::media_support::MediaSupport;
use crate::music_player::MusicTarget;
use crate::music_queue::MusicQueue;
use crate::music_queue::QueueEntry;
use crate::music_queue::Repeat;
use crate::playback_info::PlaybackInfoAnswer;
use crate::playback_info::PlaybackInfoRequest;
use crate::playback_info::PlaybackPlan;
use crate::playback_info::RequestProfile;
use crate::playback_info::StreamCaller;
use crate::playback_report::PlaybackReport;

const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// Seconds between progress reports while playing.
const REPORT_INTERVAL: f64 = 10.0;

/// Seconds between saves of the position.
const SAVE_INTERVAL: f64 = 5.0;

/// "Previous" within this many seconds goes to the previous track; later
/// it starts the track again (as jellyfin-web).
const RESTART_THRESHOLD: f64 = 3.0;

/// A report of the current track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    Start,
    Progress { paused: bool },
    Stop,
}

/// The music player's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct MusicPlayback {
    pub audio: NodeRef<Audio>,
    pub queue: RwSignal<MusicQueue>,
    pub position: RwSignal<f64>,
    pub duration: RwSignal<f64>,
    pub paused: RwSignal<bool>,
    pub volume: RwSignal<f64>,
    pub muted: RwSignal<bool>,
    pub failed: RwSignal<bool>,
    /// The Now Playing view is open.
    pub open: RwSignal<bool>,
    pub target: StoredValue<MusicTarget>,
    /// The current track's plan, once asked.
    plan: StoredValue<Option<PlaybackPlan>>,
    started: StoredValue<bool>,
    last_report: StoredValue<f64>,
    last_save: StoredValue<f64>,
    /// Where the loading track should start.
    start_at: StoredValue<f64>,
    /// Bumped for every track asked for: an older answer is dropped.
    generation: StoredValue<u32>,
}

impl MusicPlayback {
    pub fn new(target: MusicTarget) -> Self {
        Self {
            audio: NodeRef::new(),
            queue: RwSignal::new(MusicQueue::default()),
            position: RwSignal::new(0.0),
            duration: RwSignal::new(0.0),
            paused: RwSignal::new(true),
            volume: RwSignal::new(1.0),
            muted: RwSignal::new(false),
            failed: RwSignal::new(false),
            open: RwSignal::new(false),
            target: StoredValue::new(target),
            plan: StoredValue::new(None),
            started: StoredValue::new(false),
            last_report: StoredValue::new(f64::NEG_INFINITY),
            last_save: StoredValue::new(0.0),
            start_at: StoredValue::new(0.0),
            generation: StoredValue::new(0),
        }
    }

    /// Takes up the queue kept in the browser, paused where it was.
    pub fn restore(self) {
        let user_id = self.target.with_value(|target| target.user_id.clone());
        if let Some(queue) = MusicQueue::load(&user_id) {
            self.position.set(queue.position);
            self.duration
                .set(queue.current_entry().map_or(0.0, |entry| entry.seconds));
            self.queue.set(queue);
        }
    }

    /// A click anywhere: a `data-music-play` button plays its entries (or
    /// its list's, `data-music-queue`) from its `data-music-index`; with
    /// `data-music-mode` "next" or "add" it queues them (a row's own
    /// track) right after the current one or at the end.
    pub fn on_click(self, event: &MouseEvent) {
        let Some(clicked) = event
            .target()
            .and_then(|target| target.dyn_into::<Element>().ok())
        else {
            return;
        };
        let Ok(Some(button)) = clicked.closest("[data-music-play]") else {
            return;
        };
        event.prevent_default();
        let own = button
            .get_attribute("data-music-play")
            .filter(|json| !json.is_empty());
        let json = own.or_else(|| {
            let list = button.closest("[data-music-queue]").ok().flatten()?;
            list.get_attribute("data-music-queue")
        });
        let index = button
            .get_attribute("data-music-index")
            .and_then(|index| index.parse::<usize>().ok())
            .unwrap_or(0);
        let entries = json.and_then(|json| serde_json::from_str::<Vec<QueueEntry>>(&json).ok());
        let Some(mut entries) = entries.filter(|entries| !entries.is_empty()) else {
            return;
        };
        close_menu(&button);
        let mode = button.get_attribute("data-music-mode");
        if mode.is_some() && button.has_attribute("data-music-index") {
            // A row queues its own track only.
            entries = entries.into_iter().skip(index).take(1).collect();
        }
        let was_empty = self.queue.with_untracked(|queue| queue.entries.is_empty());
        match mode.as_deref() {
            Some("next") => self.queue.update(|queue| queue.insert_next(entries)),
            Some("add") => self.queue.update(|queue| queue.append(entries)),
            _ => {
                self.queue.update(|queue| queue.replace(entries, index));
                self.play_current(0.0);
                return;
            }
        }
        if was_empty {
            self.play_current(0.0);
        } else {
            self.save(true);
        }
    }

    /// Plays queue entry `index` (the view's queue).
    pub fn jump(self, index: usize) {
        self.queue
            .update(|queue| queue.current = index.min(queue.entries.len().saturating_sub(1)));
        self.play_current(0.0);
    }

    pub fn remove(self, index: usize) {
        self.queue.update(|queue| queue.remove(index));
        self.save(true);
    }

    pub fn move_entry(self, from: usize, to: usize) {
        self.queue.update(|queue| queue.move_entry(from, to));
        self.save(true);
    }

    pub fn toggle_shuffle(self) {
        let on = self
            .queue
            .with_untracked(|queue| queue.unshuffled.is_none());
        self.queue
            .update(|queue| queue.set_shuffle(on, Math::random));
        self.save(true);
    }

    pub fn cycle_repeat(self) {
        self.queue
            .update(|queue| queue.repeat = queue.repeat.cycled());
        self.save(true);
    }

    /// Plays the queue's current track from `at` seconds.
    pub fn play_current(self, at: f64) {
        self.finish_report();
        let Some(entry) = self
            .queue
            .with_untracked(|queue| queue.current_entry().cloned())
        else {
            return;
        };
        let generation = self.generation.get_value().wrapping_add(1);
        self.generation.set_value(generation);
        self.start_at.set_value(at);
        self.position.set(at);
        self.duration.set(entry.seconds);
        self.failed.set(false);
        self.save(true);
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let plan = ask_server(&target, &entry.id).await;
            if self.generation.get_value() != generation {
                return;
            }
            let (Some(plan), Some(element)) = (plan, self.element()) else {
                self.failed.set(true);
                return;
            };
            element.set_src(&plan.url);
            self.plan.set_value(Some(plan));
            drop(element.play());
        });
    }

    /// The media is ready: start where asked.
    pub fn loaded(self) {
        let at = self.start_at.get_value();
        if let Some(element) = self.element()
            && at > 0.0
        {
            element.set_current_time(at);
        }
        self.start_at.set_value(0.0);
        self.sync();
    }

    pub fn toggle_play(self) {
        if self.plan.with_value(Option::is_none) {
            // Restored after a reload: nothing is loaded yet.
            self.play_current(self.position.get_untracked());
            return;
        }
        if let Some(element) = self.element() {
            if element.paused() {
                drop(element.play());
            } else {
                drop(element.pause());
            }
        }
    }

    pub fn next(self) {
        if let Some(index) = self.queue.with_untracked(MusicQueue::following) {
            self.queue.update(|queue| queue.current = index);
            self.play_current(0.0);
        }
    }

    pub fn previous(self) {
        let first = self.queue.with_untracked(|queue| queue.current == 0);
        if first || self.position.get_untracked() > RESTART_THRESHOLD {
            self.seek_to(0.0);
            return;
        }
        self.queue.update(|queue| queue.current -= 1);
        self.play_current(0.0);
    }

    pub fn seek_to(self, seconds: f64) {
        let to = seconds.clamp(0.0, self.duration.get_untracked().max(0.0));
        match self.element() {
            Some(element) if self.plan.with_value(Option::is_some) => element.set_current_time(to),
            _ => self.position.set(to),
        }
    }

    pub fn set_volume(self, volume: f64) {
        if let Some(element) = self.element() {
            element.set_volume(volume.clamp(0.0, 1.0));
            element.set_muted(volume <= 0.0);
        }
    }

    pub fn toggle_mute(self) {
        if let Some(element) = self.element() {
            element.set_muted(!element.muted());
        }
    }

    /// The track ended: again (repeat one), the next one, or the queue
    /// stays, finished.
    pub fn ended(self) {
        self.finish_report();
        if self
            .queue
            .with_untracked(|queue| queue.repeat == Repeat::One)
        {
            self.play_current(0.0);
        } else if self
            .queue
            .with_untracked(|queue| queue.following().is_some())
        {
            self.next();
        } else {
            self.plan.set_value(None);
            self.position.set(0.0);
            self.paused.set(true);
            self.save(true);
        }
    }

    /// Playback began or went on.
    pub fn played(self) {
        self.sync();
        if self.started.get_value() {
            self.report(Report::Progress { paused: false });
        } else {
            self.started.set_value(true);
            self.report(Report::Start);
            self.queue.update(MusicQueue::record_played);
            self.save(true);
        }
    }

    pub fn paused_now(self) {
        self.sync();
        self.save(true);
        if self.started.get_value() {
            self.report(Report::Progress { paused: true });
        }
    }

    /// Copies the element's state into the bar, reports and saves now and
    /// then.
    pub fn sync(self) {
        let Some(element) = self.element() else {
            return;
        };
        let position = element.current_time();
        self.position.set(position);
        let duration = element.duration();
        if duration.is_finite() && duration > 0.0 {
            self.duration.set(duration);
        }
        self.paused.set(element.paused());
        self.volume.set(element.volume());
        self.muted.set(element.muted());
        if self.started.get_value() && position - self.last_report.get_value() >= REPORT_INTERVAL {
            self.report(Report::Progress { paused: false });
        }
        self.save(false);
    }

    /// The page is left: the stop report (the queue is kept).
    pub fn leave(self) {
        self.save(true);
        self.finish_report();
    }

    /// Keeps the queue and position in the browser (now, or when the last
    /// save is old enough).
    fn save(self, now: bool) {
        let position = self.position.get_untracked();
        if !now && (position - self.last_save.get_value()).abs() < SAVE_INTERVAL {
            return;
        }
        self.last_save.set_value(position);
        let mut queue = self.queue.get_untracked();
        queue.position = position;
        let user_id = self.target.with_value(|target| target.user_id.clone());
        queue.save(&user_id, &cookie_path());
    }

    /// The stop report of the track that played, if it started.
    fn finish_report(self) {
        if self.started.get_value() {
            self.report(Report::Stop);
            self.started.set_value(false);
        }
    }

    fn report(self, event: Report) {
        let Some(plan) = self.plan.get_value() else {
            return;
        };
        let Some(item_id) = self
            .queue
            .with_untracked(|queue| queue.current_entry().map(|entry| entry.id.clone()))
        else {
            return;
        };
        let position = self.position.get_untracked();
        self.last_report.set_value(position);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "positions are far below 2^63 ticks"
        )]
        let position_ticks = (position * TICKS_PER_SECOND) as i64;
        let report = PlaybackReport {
            item_id,
            media_source_id: plan.media_source_id.clone(),
            play_session_id: plan.play_session_id.clone(),
            position_ticks,
            is_paused: matches!(event, Report::Progress { paused: true }),
            can_seek: true,
            play_method: plan.play_method.as_str(),
            audio_stream_index: plan.audio_stream_index,
            subtitle_stream_index: None,
        };
        let api = self.target.with_value(|target| target.api.clone());
        leptos::task::spawn_local(async move {
            let (path, delivery) = match event {
                Report::Start => ("Sessions/Playing", Delivery::Normal),
                Report::Progress { .. } => ("Sessions/Playing/Progress", Delivery::Normal),
                Report::Stop => ("Sessions/Playing/Stopped", Delivery::KeepAlive),
            };
            drop(api.post_and_forget(path, &report, delivery).await);
        });
    }

    fn element(self) -> Option<HtmlMediaElement> {
        let element = self.audio.get_untracked()?;
        Some(element.into())
    }
}

/// Closes the popover menu `button` is in (a track row's menu).
fn close_menu(button: &Element) {
    let Ok(Some(menu)) = button.closest("[popover]") else {
        return;
    };
    let hide = Reflect::get(&menu, &JsValue::from_str("hidePopover"))
        .ok()
        .and_then(|hide| hide.dyn_into::<Function>().ok());
    if let Some(hide) = hide {
        drop(hide.call0(&menu));
    }
}

/// How to play track `id` (`PlaybackInfo` with the browser's profile).
async fn ask_server(target: &MusicTarget, id: &str) -> Option<PlaybackPlan> {
    let support = MediaSupport::detect();
    let profile = RequestProfile::Browser(DeviceProfile::for_browser(&support));
    let request = PlaybackInfoRequest::new(profile, 0);
    let path = format!("Items/{id}/PlaybackInfo");
    let answer: PlaybackInfoAnswer = target.api.post_json(&path, &request).await.ok()?;
    let caller = StreamCaller {
        media_path: "Audio",
        item_id: id,
        device_id: &target.device_id,
        api_key: &target.api_key,
    };
    PlaybackPlan::choose(&answer, caller)
}

/// The path the web client's cookies are set under (`{base}web`).
fn cookie_path() -> String {
    let base = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.base_uri().ok().flatten())
        .and_then(|base| Url::new(&base).ok())
        .map_or_else(|| "/".to_owned(), |url| url.pathname());
    format!("{base}web")
}
