//! `MusicPlayback`: the music player's state and what it does (ADR 0035):
//! the queue, one `<audio>` element, `PlaybackInfo` per track with the
//! browser's device profile (`Audio/{id}/stream.{container}` for direct
//! play), and the reports jellyfin-web sends (start, progress every 10 s
//! and on pause, stop), one play session per track. In a SyncPlay group
//! playing tracks, it shows and plays the group's queue (`MusicGroup`).

use std::rc::Rc;

use leptos::prelude::*;
use leptos::serde_json;
use serde::Deserialize;
use web_sys::Element;
use web_sys::HtmlMediaElement;
use web_sys::MouseEvent;
use web_sys::Url;
use web_sys::js_sys::Function;
use web_sys::js_sys::Math;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

use crate::base_url;
use crate::browser_settings;
use crate::browser_settings::MediaKind;
use crate::browser_time;
use crate::device_profile::DeviceProfile;
use crate::equalizer_chain;
use crate::group_follow;
use crate::group_follow::FollowOutcome;
use crate::group_message::QueueUpdate;
use crate::instant_mix;
use crate::media_play;
use crate::media_session;
use crate::media_session::MediaAction;
use crate::media_support::MediaSupport;
use crate::music_deck::MusicDeck;
use crate::music_deck::Preloaded;
use crate::music_gain;
use crate::music_gain::Normalization;
use crate::music_group::MusicGroup;
use crate::music_player::MusicTarget;
use crate::music_queue::MusicQueue;
use crate::music_queue::QueueEntry;
use crate::music_queue::Repeat;
use crate::native_group_media::NativeGroupMedia;
use crate::native_player::NativeEvent;
use crate::native_player::NativeMedia;
use crate::native_player::NativePlayer;
use crate::playback_info::PlaybackInfoAnswer;
use crate::playback_info::PlaybackInfoRequest;
use crate::playback_info::PlaybackPlan;
use crate::playback_info::RequestProfile;
use crate::playback_info::StreamCaller;
use crate::playback_report;
use crate::playback_report::PlaybackEvent;
use crate::playback_report::PlaybackReport;
use crate::remote_command;
use crate::remote_command::PlayMode;
use crate::remote_command::RemoteCommand;
use crate::remote_command::RemotePlay;
use crate::sync_play_follower::PlayerStep;
use crate::sync_play_link;
use crate::sync_play_link::GroupRequest;
use crate::sync_play_link::MusicHandle;
use crate::sync_play_link::PendingLoad;
use crate::sync_play_link::PlayerHandle;
use crate::track_item::TrackItems;
use crate::utc_time::UtcTime;

/// Ids per `Items?Ids=` request (the address stays short).
const LOOKUP_CHUNK: usize = 100;
/// What another client's `Rewind` and `FastForward` skip, in seconds
/// (jellyfin-web's defaults).
const REWIND_SECONDS: f64 = 10.0;
const FAST_FORWARD_SECONDS: f64 = 30.0;

/// Seconds before the end at which the next track is prepared.
const PRELOAD_SECONDS: f64 = 15.0;

/// Seconds between saves of the position.
const SAVE_INTERVAL: f64 = 5.0;

/// "Previous" within this many seconds goes to the previous track; later
/// it starts the track again (as jellyfin-web).
const RESTART_THRESHOLD: f64 = 3.0;

/// An event of the playing element's that a group hears of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowEvent {
    /// `canplay`, `seeked`.
    CanPlay,
    Waiting,
    Playing,
}

/// The music player's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct MusicPlayback {
    pub deck: MusicDeck,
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
    /// The track the start report named: its progress and stop reports
    /// name it too, though the queue has moved on by the stop.
    reported_id: StoredValue<Option<String>>,
    /// When the last report went, on the browser's clock.
    last_report: StoredValue<UtcTime>,
    last_save: StoredValue<f64>,
    /// Where the loading track should start.
    start_at: StoredValue<f64>,
    /// Bumped for every track asked for: an older answer is dropped.
    generation: StoredValue<u32>,
    /// The next track's `PlaybackInfo` is being asked.
    preparing: StoredValue<bool>,
    /// An Instant Mix was asked for this track (endless play).
    mix_asked: StoredValue<bool>,
    /// A desktop app's mpv, once connected (P15.10e).
    native: StoredValue<Option<NativePlayer>, LocalStorage>,
    /// In a SyncPlay group playing tracks (P21.6).
    pub group: MusicGroup,
}

impl MusicPlayback {
    pub fn new(target: MusicTarget) -> Self {
        Self {
            deck: MusicDeck::new(),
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
            reported_id: StoredValue::new(None),
            last_report: StoredValue::new(UtcTime(f64::NEG_INFINITY)),
            last_save: StoredValue::new(0.0),
            start_at: StoredValue::new(0.0),
            generation: StoredValue::new(0),
            preparing: StoredValue::new(false),
            mix_asked: StoredValue::new(false),
            native: StoredValue::new_local(None),
            group: MusicGroup::new(),
        }
    }

    /// Loads this device's equalizer profile (P23.8p) into the audio
    /// chain; again whenever the settings page changes it.
    pub fn load_equalizer(self) {
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let profile = equalizer_chain::load_active(&target.api, &target.user_id).await;
            self.deck.set_equalizer(profile).await;
        });
    }

    /// Whether `event` changed this user's equalizer profile.
    pub fn is_equalizer_change(self, event: &web_sys::Event) -> bool {
        self.target
            .with_value(|target| equalizer_chain::is_change(event, &target.user_id))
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
        let mode = match button.get_attribute("data-music-mode").as_deref() {
            Some("next") => PlayMode::Next,
            Some("add") => PlayMode::Last,
            _ => PlayMode::Now,
        };
        if mode != PlayMode::Now && button.has_attribute("data-music-index") {
            // A row queues its own track only.
            entries = entries.into_iter().skip(index).take(1).collect();
        }
        self.take(entries, index, mode, 0.0);
    }

    /// Plays `entries` from entry `index` at `at` seconds instead of the
    /// queue, or queues them after the current track or at the end (the
    /// group's queue in a SyncPlay group).
    fn take(self, entries: Vec<QueueEntry>, index: usize, mode: PlayMode, at: f64) {
        if self.plays_for_group() {
            let item_ids: Vec<String> = entries.into_iter().map(|entry| entry.id).collect();
            sync_play_link::request(match mode {
                PlayMode::Next => GroupRequest::Queue {
                    item_ids,
                    next: true,
                },
                PlayMode::Last => GroupRequest::Queue {
                    item_ids,
                    next: false,
                },
                PlayMode::Now => GroupRequest::NewQueue { item_ids, index },
            });
            return;
        }
        let was_empty = self.queue.with_untracked(|queue| queue.entries.is_empty());
        match mode {
            PlayMode::Next => self.queue.update(|queue| queue.insert_next(entries)),
            PlayMode::Last => self.queue.update(|queue| queue.append(entries)),
            PlayMode::Now => {
                self.queue.update(|queue| queue.replace(entries, index));
                self.play_current(at);
                return;
            }
        }
        if was_empty {
            self.play_current(0.0);
        } else {
            self.save(true);
        }
    }

    /// Plays or queues the tracks of the `Play` another client sent
    /// (P23.7a), which navigation.js left in session storage.
    pub fn take_remote_play(self) {
        let storage = web_sys::window().and_then(|window| window.session_storage().ok().flatten());
        let Some(storage) = storage else {
            return;
        };
        let text = storage
            .get_item(remote_command::PENDING_PLAY)
            .ok()
            .flatten();
        drop(storage.remove_item(remote_command::PENDING_PLAY));
        let Some(play) = text.as_deref().and_then(RemotePlay::parse) else {
            return;
        };
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let found = look_up_tracks(&target, &play.item_ids).await;
            // The start item's place among the tracks kept (the first
            // when it is not one), counted by place: a track may be
            // asked for twice.
            let index = found
                .iter()
                .position(|(at, _)| *at == play.start_index)
                .unwrap_or(0);
            let entries: Vec<QueueEntry> = found.into_iter().map(|(_, entry)| entry).collect();
            if !entries.is_empty() {
                self.take(entries, index, play.mode, play.start_seconds);
            }
        });
    }

    /// A command from another client (P23.7a), when there is a queue.
    pub fn remote(self, command: RemoteCommand) {
        if self.queue.with_untracked(|queue| queue.entries.is_empty()) {
            return;
        }
        let (paused, muted) = (self.paused.get_untracked(), self.muted.get_untracked());
        let (position, volume) = (self.position.get_untracked(), self.volume.get_untracked());
        match command {
            RemoteCommand::Pause | RemoteCommand::Stop if !paused => self.toggle_play(),
            RemoteCommand::Unpause if paused => self.toggle_play(),
            RemoteCommand::PlayPause => self.toggle_play(),
            RemoteCommand::NextTrack => self.next(),
            RemoteCommand::PreviousTrack => self.previous(),
            RemoteCommand::Seek(seconds) => self.seek_to(seconds),
            RemoteCommand::Rewind => self.seek_to(position - REWIND_SECONDS),
            RemoteCommand::FastForward => self.seek_to(position + FAST_FORWARD_SECONDS),
            RemoteCommand::SetVolume(to) => self.set_volume(to),
            RemoteCommand::VolumeUp => self.set_volume(volume + remote_command::VOLUME_STEP),
            RemoteCommand::VolumeDown => self.set_volume(volume - remote_command::VOLUME_STEP),
            RemoteCommand::Mute if !muted => self.toggle_mute(),
            RemoteCommand::Unmute if muted => self.toggle_mute(),
            RemoteCommand::ToggleMute => self.toggle_mute(),
            RemoteCommand::SetRepeat(repeat) => self.set_repeat(repeat),
            RemoteCommand::SetShuffle(on) => self.set_shuffle(on),
            _ => {}
        }
        if command == RemoteCommand::Stop {
            self.finish_report();
        }
    }

    /// Plays queue entry `index` (the view's queue).
    pub fn jump(self, index: usize) {
        if self.group.is_active() {
            self.request_row(index, GroupRequest::SetEntry);
            return;
        }
        self.queue
            .update(|queue| queue.current = index.min(queue.entries.len().saturating_sub(1)));
        self.play_current(0.0);
    }

    pub fn remove(self, index: usize) {
        if self.group.is_active() {
            self.request_row(index, GroupRequest::RemoveEntry);
            return;
        }
        self.queue.update(|queue| queue.remove(index));
        self.save(true);
    }

    /// The viewer is done with the player: playback stops, the queue is
    /// forgotten and the bar goes until something plays again. Not in a
    /// SyncPlay group, whose queue it is (the group is left instead).
    pub fn close(self) {
        if self.group.is_active() {
            return;
        }
        self.finish_report();
        self.with_native(NativePlayer::stop);
        self.deck.clear();
        if let Some(element) = self.element() {
            drop(element.pause());
            drop(element.remove_attribute("src"));
            element.load();
        }
        self.plan.set_value(None);
        self.paused.set(true);
        self.failed.set(false);
        self.open.set(false);
        self.position.set(0.0);
        self.duration.set(0.0);
        self.queue.set(MusicQueue::default());
        self.save(true);
        media_session::clear();
    }

    pub fn move_entry(self, from: usize, to: usize) {
        if self.group.is_active() {
            if let (Some(entry), Some(index)) = (self.group.row(from), self.group.group_index(to)) {
                sync_play_link::request(GroupRequest::MoveEntry { entry, index });
            }
            return;
        }
        self.queue.update(|queue| queue.move_entry(from, to));
        self.save(true);
    }

    pub fn toggle_shuffle(self) {
        let on = self
            .queue
            .with_untracked(|queue| queue.unshuffled.is_none());
        self.set_shuffle(on);
    }

    fn set_shuffle(self, on: bool) {
        if self.group.is_active() {
            sync_play_link::request(GroupRequest::Shuffle(on));
            return;
        }
        self.queue
            .update(|queue| queue.set_shuffle(on, Math::random));
        self.save(true);
    }

    pub fn cycle_repeat(self) {
        self.set_repeat(self.queue.with_untracked(|queue| queue.repeat.cycled()));
    }

    fn set_repeat(self, repeat: Repeat) {
        if self.group.is_active() {
            sync_play_link::request(GroupRequest::Repeat(repeat));
            return;
        }
        self.queue.update(|queue| queue.repeat = repeat);
        self.save(true);
    }

    /// Plays the queue's current track from `at` seconds.
    pub fn play_current(self, at: f64) {
        self.finish_report();
        self.deck.clear();
        self.preparing.set_value(false);
        self.mix_asked.set_value(false);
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
        media_session::set_metadata(&entry);
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let plan = ask_server(&target, &entry.id).await;
            if self.generation.get_value() != generation {
                return;
            }
            let Some(plan) = plan else {
                self.failed.set(true);
                return;
            };
            if NativePlayer::is_present() {
                let loaded = self.play_native(&plan, at).await;
                self.plan.set_value(Some(plan));
                self.failed.set(!loaded);
                return;
            }
            let Some(element) = self.element() else {
                self.failed.set(true);
                return;
            };
            // A group's entry waits, paused, for the group's start: loaded
            // fully, for `canplay` (the ready report) to come.
            let in_group = self.group.follow.is_active();
            if in_group {
                element.set_preload("auto");
            }
            element.set_src(&plan.url);
            self.plan.set_value(Some(plan));
            let factor = gain_factor(&target, &entry).await;
            if self.generation.get_value() != generation {
                return;
            }
            self.deck
                .gain
                .apply(self.deck.active_index(), &element, factor)
                .await;
            if !in_group && self.generation.get_value() == generation {
                media_play::play(&element);
            }
        });
    }

    /// Element `which` is ready: start where asked (not for the next
    /// track, preloaded on the standby element).
    pub fn loaded(self, which: usize) {
        if !self.deck.is_active(which) {
            return;
        }
        let at = self.start_at.get_value();
        if let Some(element) = self.element()
            && at > 0.0
        {
            element.set_current_time(at);
        }
        self.start_at.set_value(0.0);
        self.sync(which);
    }

    pub fn toggle_play(self) {
        if self.group.is_active() {
            let request = if !self.group.follow.is_active() {
                // The group's queue ran out: the shown track again.
                let current = self.queue.with_untracked(|queue| queue.current);
                self.group.row(current).map(GroupRequest::SetEntry)
            } else if self.paused.get_untracked() {
                Some(GroupRequest::Unpause)
            } else {
                Some(GroupRequest::Pause)
            };
            if let Some(request) = request {
                sync_play_link::request(request);
            }
            return;
        }
        if self.plan.with_value(Option::is_none) {
            // Restored after a reload: nothing is loaded yet.
            self.play_current(self.position.get_untracked());
            return;
        }
        let paused = self.paused.get_untracked();
        if self.with_native(|native| {
            if paused {
                native.play()
            } else {
                native.pause()
            }
        }) {
            return;
        }
        if let Some(element) = self.element() {
            if element.paused() {
                media_play::play(&element);
            } else {
                drop(element.pause());
            }
        }
    }

    pub fn next(self) {
        if self.group.is_active() {
            sync_play_link::request(GroupRequest::NextItem);
            return;
        }
        let Some(index) = self.queue.with_untracked(MusicQueue::following) else {
            return;
        };
        if self.is_preloaded(index) && !self.deck.is_fading() {
            self.advance(false);
        } else {
            self.queue.update(|queue| queue.current = index);
            self.play_current(0.0);
        }
    }

    pub fn previous(self) {
        let first = self.queue.with_untracked(|queue| queue.current == 0);
        if self.group.is_active() && !first && self.position.get_untracked() <= RESTART_THRESHOLD {
            sync_play_link::request(GroupRequest::PreviousItem);
            return;
        }
        if first || self.position.get_untracked() > RESTART_THRESHOLD {
            self.seek_to(0.0);
            return;
        }
        self.queue.update(|queue| queue.current -= 1);
        self.play_current(0.0);
    }

    pub fn seek_to(self, seconds: f64) {
        let to = seconds.clamp(0.0, self.duration.get_untracked().max(0.0));
        if self.group.is_active() {
            self.position.set(to);
            sync_play_link::request(GroupRequest::Seek(to));
            return;
        }
        if self.with_native(|native| native.seek_to(to)) {
            self.position.set(to);
            return;
        }
        match self.element() {
            Some(element) if self.plan.with_value(Option::is_some) => element.set_current_time(to),
            _ => self.position.set(to),
        }
    }

    pub fn set_volume(self, volume: f64) {
        let volume = volume.clamp(0.0, 1.0);
        self.volume.set(volume);
        self.muted.set(volume <= 0.0);
        self.deck.set_volume(volume, volume <= 0.0);
        self.with_native(|native| {
            native.set_volume(volume);
            native.set_muted(volume <= 0.0);
        });
    }

    pub fn toggle_mute(self) {
        let muted = !self.muted.get_untracked();
        self.muted.set(muted);
        self.deck.set_volume(self.volume.get_untracked(), muted);
        self.with_native(|native| native.set_muted(muted));
    }

    /// Element `which` ended: when it plays, the track again (repeat
    /// one), the next one (gapless when preloaded), or the queue stays,
    /// finished; the previous track ending as it fades out is done.
    pub fn ended(self, which: usize) {
        if !self.deck.is_active(which) {
            // The fade ends with the old track: the new one at full volume.
            self.deck.fade(1.0, self.volume.get_untracked());
            return;
        }
        if self.group.follow.is_active() {
            // The group moves on (or repeats) for everyone.
            self.finish_report();
            sync_play_link::request(GroupRequest::NextItem);
            return;
        }
        self.track_finished();
    }

    /// The current track ended: again (repeat one), the next one, or the
    /// queue stays, finished.
    fn track_finished(self) {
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

    /// Element `which` failed: the playing one's track stopped (its stop
    /// report, as jellyfin-web sends on a playback error).
    pub fn failed_now(self, which: usize) {
        if !self.deck.is_active(which) {
            return;
        }
        self.failed.set(true);
        self.finish_report();
    }

    /// Element `which` began or went on playing.
    pub fn played(self, which: usize) {
        if !self.deck.is_active(which) {
            return;
        }
        self.sync(which);
        self.on_playing();
    }

    /// Playback began (the start report, the history) or went on.
    fn on_playing(self) {
        media_session::set_playing(true);
        self.paused.set(false);
        if self.started.get_value() {
            self.report(PlaybackEvent::Progress { paused: false });
        } else {
            self.started.set_value(true);
            self.report(PlaybackEvent::Start);
            self.queue.update(MusicQueue::record_played);
            self.save(true);
        }
    }

    /// Element `which` paused (a standby element's pauses are its own).
    pub fn paused_now(self, which: usize) {
        if !self.deck.is_active(which) {
            return;
        }
        self.sync(which);
        self.on_paused();
    }

    /// Playback paused: saved and reported.
    fn on_paused(self) {
        media_session::set_playing(false);
        self.paused.set(true);
        self.save(true);
        if self.started.get_value() {
            self.report(PlaybackEvent::Progress { paused: true });
        }
    }

    /// Copies element `which`'s state into the bar when it plays, reports
    /// and saves now and then, and looks ahead to the next track.
    pub fn sync(self, which: usize) {
        if !self.deck.is_active(which) {
            return;
        }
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
        if !self.deck.is_fading() {
            self.volume.set(element.volume());
        }
        self.muted.set(element.muted());
        self.heartbeat();
        self.save(false);
        let duration = self.duration.get_untracked();
        media_session::set_position(position, duration);
        if self.group.is_active() {
            // No crossfade, preloading or endless play: the group decides.
            self.group.follow.keep_in_step(&element);
            return;
        }
        let crossfade = f64::from(self.deck.crossfade.get_untracked());
        if self.deck.is_fading() {
            self.deck
                .fade(position / crossfade.max(0.5), self.volume.get_untracked());
        }
        self.look_ahead(duration - position, crossfade);
    }

    /// Near the end: preloads the next track, asks an Instant Mix when the
    /// queue runs out (endless play), and starts the crossfade.
    fn look_ahead(self, remaining: f64, crossfade: f64) {
        if remaining > PRELOAD_SECONDS.max(crossfade + 2.0) || self.deck.is_fading() {
            return;
        }
        let (following, repeat) = self
            .queue
            .with_untracked(|queue| (queue.following(), queue.repeat));
        if self.native.with_value(Option::is_some) {
            // mpv plays one track at a time: only endless play applies.
            if following.is_none() && repeat == Repeat::Off && !self.mix_asked.get_value() {
                self.extend_with_mix();
            }
            return;
        }
        match following {
            _ if repeat == Repeat::One => {}
            Some(index) if !self.is_preloaded(index) => self.prepare(index),
            Some(_) if crossfade > 0.0 && remaining <= crossfade => self.advance(true),
            None if !self.mix_asked.get_value() => self.extend_with_mix(),
            _ => {}
        }
    }

    /// Whether queue entry `index` is the track preloaded.
    fn is_preloaded(self, index: usize) -> bool {
        self.queue.with_untracked(|queue| {
            queue
                .entries
                .get(index)
                .is_some_and(|entry| self.deck.has_next_at(index, &entry.id))
        })
    }

    /// Asks how to play queue entry `index` and preloads it.
    fn prepare(self, index: usize) {
        if self.preparing.get_value() {
            return;
        }
        let Some(entry) = self
            .queue
            .with_untracked(|queue| queue.entries.get(index).cloned())
        else {
            return;
        };
        self.preparing.set_value(true);
        let generation = self.generation.get_value();
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let plan = ask_server(&target, &entry.id).await;
            self.preparing.set_value(false);
            let still = self.queue.with_untracked(|queue| queue.following()) == Some(index);
            if let Some(plan) = plan.filter(|_| still && self.generation.get_value() == generation)
            {
                self.deck.preload(Preloaded {
                    index,
                    item_id: entry.id.clone(),
                    plan,
                });
                // The standby element, which the preload just filled.
                let standby = 1 - self.deck.active_index();
                let factor = gain_factor(&target, &entry).await;
                if let Some(element) = self.deck.element(standby)
                    && self.deck.has_next_at(index, &entry.id)
                {
                    self.deck.gain.apply(standby, &element, factor).await;
                }
            }
        });
    }

    /// The preloaded next track takes over (gapless, or crossfading).
    fn advance(self, fade: bool) {
        // The elements' `muted` silences them: their volume stays the
        // viewer's, which `sync` copies back into the bar.
        let volume = self.volume.get_untracked();
        self.finish_report();
        let Some(next) = self.deck.advance(volume, fade) else {
            return;
        };
        self.queue.update(|queue| queue.current = next.index);
        self.plan.set_value(Some(next.plan));
        self.mix_asked.set_value(false);
        self.position.set(0.0);
        let entry = self
            .queue
            .with_untracked(|queue| queue.current_entry().cloned());
        if let Some(entry) = entry {
            self.duration.set(entry.seconds);
            media_session::set_metadata(&entry);
        }
        self.save(true);
    }

    /// Endless play: appends an Instant Mix of the current track.
    fn extend_with_mix(self) {
        self.mix_asked.set_value(true);
        let (id, queued) = self.queue.with_untracked(|queue| {
            let id = queue.current_entry().map(|entry| entry.id.clone());
            let queued: Vec<String> = queue.entries.iter().map(|entry| entry.id.clone()).collect();
            (id, queued)
        });
        let Some(id) = id else {
            return;
        };
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            let entries = instant_mix::entries(&target, &id, &queued).await;
            if !entries.is_empty() {
                self.queue.update(|queue| queue.append(entries));
                self.save(true);
            }
        });
    }

    /// An action of the system's media controls.
    pub fn media_action(self, action: MediaAction) {
        match action {
            // Explicit: the app pauses when headphones are unplugged,
            // which must not start paused music.
            MediaAction::Play if self.paused.get_untracked() => self.toggle_play(),
            MediaAction::Pause if !self.paused.get_untracked() => self.toggle_play(),
            MediaAction::Play | MediaAction::Pause => {}
            MediaAction::PlayPause => self.toggle_play(),
            MediaAction::Previous => self.previous(),
            MediaAction::Next => self.next(),
            MediaAction::Stop => self.close(),
            MediaAction::SeekTo(seconds) => self.seek_to(seconds),
            MediaAction::SeekBy(seconds) => self.seek_to(self.position.get_untracked() + seconds),
        }
    }

    /// The page is left: the stop report (the queue is kept).
    pub fn leave(self) {
        self.save(true);
        self.finish_report();
        // The page goes: mpv stops with it (the queue resumes after).
        self.with_native(NativePlayer::stop);
    }

    /// mpv as a group's steps drive it.
    fn native_media(self) -> NativeGroupMedia {
        NativeGroupMedia {
            position: self.position,
            paused: self.paused,
            native: self.native,
        }
    }

    /// Runs `act` on mpv when it plays; whether it did.
    fn with_native(self, act: impl FnOnce(&NativePlayer)) -> bool {
        self.native
            .with_value(|native| native.as_ref().map(act))
            .is_some()
    }

    /// Plays `plan` in the desktop app's mpv from `at` seconds; whether
    /// it could.
    async fn play_native(self, plan: &PlaybackPlan, at: f64) -> bool {
        if self.native.with_value(Option::is_none) {
            let Some(native) = NativePlayer::connect(move |event| self.on_native(event)).await
            else {
                return false;
            };
            self.native.set_value(Some(native));
        }
        let Some(url) = base_url::absolute(&plan.url) else {
            return false;
        };
        let media = NativeMedia {
            kind: "music",
            url: &url,
            start_seconds: at,
            // A group's entry waits, paused, for the group's start.
            autoplay: !self.group.follow.is_active(),
            audio: String::new(),
            subtitle: String::new(),
        };
        let loaded = self.with_native(|native| native.load(&media));
        if loaded && self.group.follow.is_active() {
            self.paused.set(true);
            self.group.follow.expect_at(&self.native_media(), at);
        }
        loaded
    }

    /// An event from mpv.
    fn on_native(self, event: NativeEvent) {
        match event {
            NativeEvent::Playing => {
                self.on_playing();
                self.group.follow.playing(&self.native_media());
            }
            NativeEvent::Paused => {
                self.on_paused();
                self.group.follow.reached(&self.native_media());
            }
            NativeEvent::Buffering => self.group.follow.waiting(&self.native_media()),
            NativeEvent::Position(seconds) => {
                self.position.set(seconds);
                self.group.follow.reached(&self.native_media());
                self.group.follow.keep_in_step(&self.native_media());
                self.heartbeat();
                self.save(false);
                let duration = self.duration.get_untracked();
                media_session::set_position(seconds, duration);
                if !self.group.is_active() {
                    self.look_ahead(duration - seconds, 0.0);
                }
            }
            NativeEvent::Duration(seconds) if seconds > 0.0 => self.duration.set(seconds),
            NativeEvent::Duration(_) => {}
            NativeEvent::Finished if self.group.follow.is_active() => {
                self.finish_report();
                sync_play_link::request(GroupRequest::NextItem);
            }
            NativeEvent::Finished => self.track_finished(),
            NativeEvent::Error => {
                self.failed.set(true);
                self.finish_report();
            }
        }
    }

    /// Keeps the queue and position in the browser (now, or when the last
    /// save is old enough).
    fn save(self, now: bool) {
        if self.group.is_active() {
            // The browser's own queue stays kept for after.
            return;
        }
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

    /// A progress report when one is due (`playback_report::REPORT_INTERVAL`),
    /// paused or not: on the position's moves and the player's timer.
    pub fn heartbeat(self) {
        if self.started.get_value()
            && playback_report::is_due(self.last_report.get_value(), browser_time::now())
        {
            let paused = self.paused.get_untracked();
            self.report(PlaybackEvent::Progress { paused });
        }
    }

    /// The stop report of the track that played, if it started.
    fn finish_report(self) {
        if self.started.get_value() {
            self.report(PlaybackEvent::Stop);
            self.started.set_value(false);
            self.reported_id.set_value(None);
        }
    }

    fn report(self, event: PlaybackEvent) {
        if !self.target.with_value(|target| target.reports) {
            return;
        }
        let item_id = if event == PlaybackEvent::Start {
            let current = self
                .queue
                .with_untracked(|queue| queue.current_entry().map(|entry| entry.id.clone()));
            self.reported_id.set_value(current.clone());
            current
        } else {
            self.reported_id.get_value()
        };
        let (Some(item_id), Some(plan)) = (item_id, self.plan.get_value()) else {
            return;
        };
        let position = self.position.get_untracked();
        self.last_report.set_value(browser_time::now());
        let report = PlaybackReport {
            subtitle_stream_index: None,
            ..PlaybackReport::new(item_id, &plan, position, event)
        };
        self.target
            .with_value(|target| report.send(&target.api, event));
    }

    /// Play buttons and queue changes go to the group: the bar follows
    /// it, or it has no queue yet.
    fn plays_for_group(self) -> bool {
        self.group.is_active() || (sync_play_link::in_group() && self.group.has_no_queue())
    }

    /// `request` for the queue entry of the bar's row `index`.
    fn request_row(self, index: usize, request: impl FnOnce(String) -> GroupRequest) {
        if let Some(entry) = self.group.row(index) {
            sync_play_link::request(request(entry));
        }
    }

    /// The group's side of the bar, for the SyncPlay bar to call.
    pub fn music_handle(self) -> MusicHandle {
        MusicHandle {
            queue: Rc::new(move |update| self.group_queue(update)),
            load: Rc::new(move |pending| self.group_load(pending)),
            claim: Rc::new(move |pending| self.group_claim(pending)),
            left: Rc::new(move || self.group_left()),
        }
    }

    fn player_handle(self) -> PlayerHandle {
        PlayerHandle {
            media: Rc::new(move || {
                if !self.group.follow.is_active() {
                    return None;
                }
                if self.native.with_value(Option::is_some) {
                    return Some(group_follow::media_state(&self.native_media()));
                }
                Some(group_follow::media_state(&self.element()?))
            }),
            step: Rc::new(move |step| self.group_step(step)),
        }
    }

    /// The group's queue changed: shown, while the bar follows the group.
    fn group_queue(self, update: &QueueUpdate) {
        self.group.set_update(update);
        if !self.group.is_active() {
            return;
        }
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            self.group.look_up(&target, None).await;
            self.show_group_queue();
        });
    }

    fn show_group_queue(self) {
        if !self.group.is_active() {
            return;
        }
        let history = self.queue.with_untracked(|queue| queue.history.clone());
        if let Some(queue) = self.group.queue(history) {
            self.queue.set(queue);
        }
    }

    /// A new entry of the group's that no player is attached for: a track
    /// plays here (paused until the group starts), anything else opens its
    /// page.
    fn group_load(self, pending: PendingLoad) {
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            self.group.look_up(&target, Some(&pending.item_id)).await;
            let here = self.group.is_track(&pending.item_id) == Some(true);
            if !here {
                self.group_left();
                sync_play_link::open_page(pending);
                return;
            }
            self.group_start(pending);
        });
    }

    /// `MusicHandle::claim`.
    fn group_claim(self, pending: PendingLoad) {
        let target = self.target.get_value();
        leptos::task::spawn_local(async move {
            self.group.look_up(&target, Some(&pending.item_id)).await;
            if self.group.is_track(&pending.item_id) == Some(true)
                && sync_play_link::take_pending_entry(&pending.entry)
            {
                self.group_start(pending);
            }
        });
    }

    /// Plays the group's entry `pending` (a track) here.
    fn group_start(self, pending: PendingLoad) {
        if !self.group.is_active() {
            self.group.active.set(true);
        }
        sync_play_link::attach_player(self.player_handle());
        self.show_group_queue();
        if let Some(row) = self.group.row_of(&pending.entry) {
            self.queue.update(|queue| queue.current = row);
        }
        self.group.follow.begin(pending.item_id);
        self.play_current(pending.position);
    }

    fn group_step(self, step: PlayerStep) {
        if let PlayerStep::Load {
            item_id,
            entry,
            position,
        } = step
        {
            self.group_load(PendingLoad {
                item_id,
                entry,
                position,
            });
            return;
        }
        let outcome = if self.native.with_value(Option::is_some) {
            self.group.follow.step(&self.native_media(), step)
        } else {
            let Some(element) = self.element() else {
                return;
            };
            self.group.follow.step(&element, step)
        };
        match outcome {
            FollowOutcome::Done | FollowOutcome::OpenItem(_) => {}
            FollowOutcome::Stop => self.group.follow.end(),
        }
    }

    /// An event of element `which`'s, for the group.
    pub fn followed(self, which: usize, event: FollowEvent) {
        if !self.deck.is_active(which) || !self.group.follow.is_active() {
            return;
        }
        let Some(element) = self.element() else {
            return;
        };
        match event {
            FollowEvent::CanPlay => self.group.follow.can_play(&element),
            FollowEvent::Waiting => self.group.follow.waiting(&element),
            FollowEvent::Playing => self.group.follow.playing(&element),
        }
    }

    /// The browser left the group, or its queue moved on to a video: the
    /// browser's own queue again, paused.
    fn group_left(self) {
        if !self.group.is_active() {
            return;
        }
        self.group.active.set(false);
        if self.group.follow.is_active() {
            self.group.follow.end();
        }
        self.finish_report();
        self.deck.clear();
        if let Some(element) = self.element() {
            drop(element.pause());
            element.set_playback_rate(1.0);
            drop(element.remove_attribute("src"));
            element.load();
        }
        self.plan.set_value(None);
        self.paused.set(true);
        self.queue.set(MusicQueue::default());
        self.restore();
    }

    fn element(self) -> Option<HtmlMediaElement> {
        self.deck.active()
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
    // A desktop app's mpv plays what its own profile says (P15.10e).
    let native = NativePlayer::is_present()
        .then(NativePlayer::device_profile)
        .flatten();
    let profile = match native {
        Some(profile) => RequestProfile::Native(profile),
        None => RequestProfile::Browser(DeviceProfile::for_browser(
            &MediaSupport::detect(),
            browser_settings::profile_limits(),
        )),
    };
    let mut request = PlaybackInfoRequest::new(profile, 0);
    if let Some(limit) = browser_settings::chosen_limit(&target.api, MediaKind::Audio).await {
        request.max_streaming_bitrate = limit;
    }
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

/// The gain factor for `entry` by the user's normalization choice: its
/// own gain or its album's (asked for, as jellyfin-web asks for the
/// album, when the choice wants it or the track has none).
async fn gain_factor(target: &MusicTarget, entry: &QueueEntry) -> f64 {
    let choice = Normalization::from_stored(
        browser_settings::stored_for_user(&target.user_id, music_gain::NORMALIZATION_KEY)
            .as_deref(),
    );
    let wants_album = match choice {
        Normalization::AlbumGain => true,
        Normalization::TrackGain => entry.gain.is_none(),
        Normalization::Off => false,
    };
    let album = match entry.album_id.as_deref().filter(|_| wants_album) {
        Some(album) => target
            .api
            .get_json::<GainAnswer>(&format!("Items/{album}?userId={}", target.user_id))
            .await
            .ok()
            .and_then(|answer| answer.normalization_gain),
        None => None,
    };
    choice.factor(entry.gain, album)
}

/// An item's `NormalizationGain`, the field we read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GainAnswer {
    #[serde(default)]
    normalization_gain: Option<f32>,
}

/// The tracks among `ids`, in that order, each with its place in `ids`
/// (unknown ones, videos and folders left out; a track listed twice, as
/// a playlist may list it, is there twice).
async fn look_up_tracks(target: &MusicTarget, ids: &[String]) -> Vec<(usize, QueueEntry)> {
    let mut found: Vec<QueueEntry> = Vec::new();
    for chunk in ids.chunks(LOOKUP_CHUNK) {
        let path = format!("Items?Ids={}&UserId={}", chunk.join(","), target.user_id);
        let Ok(answer) = target.api.get_json::<TrackItems>(&path).await else {
            return Vec::new();
        };
        for item in answer.items {
            if item.is_track() {
                found.push(item.into_entry());
            }
        }
    }
    in_order(ids, &found)
}

/// The entries of `found` in the order of `ids`, each with its place
/// there; an id listed twice gives its entry twice.
fn in_order(ids: &[String], found: &[QueueEntry]) -> Vec<(usize, QueueEntry)> {
    let mut entries = Vec::new();
    for (at, id) in ids.iter().enumerate() {
        if let Some(entry) = found.iter().find(|entry| &entry.id == id) {
            entries.push((at, entry.clone()));
        }
    }
    entries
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> QueueEntry {
        QueueEntry {
            id: id.to_owned(),
            name: String::new(),
            artists: String::new(),
            album: String::new(),
            image: None,
            seconds: 60.0,
            has_lyrics: None,
            gain: None,
            album_id: None,
        }
    }

    #[test]
    fn a_track_asked_for_twice_is_queued_twice() {
        let ids: Vec<String> = ["a", "video", "b", "a"]
            .iter()
            .map(|id| (*id).to_owned())
            .collect();
        let found = [entry("b"), entry("a")];
        let places: Vec<(usize, String)> = in_order(&ids, &found)
            .into_iter()
            .map(|(at, entry)| (at, entry.id))
            .collect();
        assert_eq!(
            places,
            [
                (0, "a".to_owned()),
                (2, "b".to_owned()),
                (3, "a".to_owned())
            ],
            "in the asked order, the video left out, a twice"
        );
    }
}
