//! `GroupFollow`: the video player in a SyncPlay group (P21.3c, ADR
//! 0064). The group's steps drive the media element (timed plays and
//! pauses on the browser's clock, seeks); the element's events become
//! the member's reports: ready once an entry or a seek can play,
//! buffering while it stalls, ready again (playing) when it resumes.
//! While it plays, it keeps to where the group is (the last start's
//! anchor) by speed (`SpeedCorrection`), or asks for a catch-up.

use leptos::prelude::*;
use web_sys::HtmlMediaElement;

use crate::browser_time;
use crate::sync_play_follower::MediaState;
use crate::sync_play_follower::PlayerStep;
use crate::sync_play_follower::ReportKind;
use crate::sync_play_follower::SpeedChange;
use crate::sync_play_follower::SpeedCorrection;
use crate::sync_play_link;
use crate::sync_play_link::GroupRequest;
use crate::sync_play_link::PendingLoad;
use crate::utc_time::UtcTime;

/// What the player does after a step `GroupFollow` cannot do alone.
#[derive(Debug, Clone, PartialEq)]
pub enum FollowOutcome {
    Done,
    /// Another item's entry: its page opens, and its player starts it.
    OpenItem(PendingLoad),
    /// The group stopped: the player leaves it.
    Stop,
}

/// The player's group state; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct GroupFollow {
    /// The item shown, while it plays a group's entry.
    item_id: StoredValue<Option<String>>,
    /// Report ready (paused) once the element can play: a new entry or a
    /// seek the group asked for.
    ready_pending: StoredValue<bool>,
    /// A buffering report was sent and not yet followed by ready.
    buffering: StoredValue<bool>,
    /// Bumped for every step: an older timed play or pause is dropped.
    generation: StoredValue<u32>,
    /// Where the group is while it plays: this position (seconds) at
    /// this browser moment.
    anchor: StoredValue<Option<Anchor>>,
    speed: StoredValue<SpeedCorrection>,
}

/// A position of the group's at a browser moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    at: UtcTime,
    position: f64,
}

impl Anchor {
    /// The group's position at `now`, in seconds.
    fn position_at(self, now: UtcTime) -> f64 {
        self.position + (now - self.at) / 1000.0
    }
}

impl Default for GroupFollow {
    fn default() -> Self {
        Self::new()
    }
}

impl GroupFollow {
    pub fn new() -> Self {
        Self {
            item_id: StoredValue::new(None),
            ready_pending: StoredValue::new(false),
            buffering: StoredValue::new(false),
            generation: StoredValue::new(0),
            anchor: StoredValue::new(None),
            speed: StoredValue::new(SpeedCorrection::default()),
        }
    }

    pub fn is_active(self) -> bool {
        self.item_id.with_value(Option::is_some)
    }

    /// The player shows `item_id` for the group; ready once it can play.
    pub fn begin(self, item_id: String) {
        self.item_id.set_value(Some(item_id));
        self.ready_pending.set_value(true);
        self.buffering.set_value(false);
    }

    pub fn end(self) {
        self.item_id.set_value(None);
        self.next_generation();
        sync_play_link::leave_player();
    }

    /// Back to normal speed, no anchor: the group is not playing.
    fn unanchor(self, element: &HtmlMediaElement) {
        self.anchor.set_value(None);
        self.speed.set_value(SpeedCorrection::default());
        element.set_playback_rate(1.0);
    }

    fn next_generation(self) -> u32 {
        let generation = self.generation.get_value().wrapping_add(1);
        self.generation.set_value(generation);
        generation
    }

    /// Does `step` on `element`.
    pub fn step(self, element: &HtmlMediaElement, step: PlayerStep) -> FollowOutcome {
        let generation = self.next_generation();
        if !matches!(step, PlayerStep::Seek(_) | PlayerStep::PlayAt { .. }) {
            self.unanchor(element);
        }
        match step {
            PlayerStep::Seek(seconds) => element.set_current_time(seconds),
            PlayerStep::Pause => drop(element.pause()),
            PlayerStep::PlayAt { at, position } => {
                self.anchor.set_value(Some(Anchor { at, position }));
                let element = element.clone();
                leptos::task::spawn_local(async move {
                    browser_time::sleep_until(at).await;
                    if self.generation.try_get_value() == Some(generation) {
                        drop(element.play());
                    }
                });
            }
            PlayerStep::PauseAt { at, position } => {
                let element = element.clone();
                leptos::task::spawn_local(async move {
                    browser_time::sleep_until(at).await;
                    if self.generation.try_get_value() == Some(generation) {
                        drop(element.pause());
                        element.set_current_time(position);
                    }
                });
            }
            PlayerStep::SeekAndReport(seconds) => {
                drop(element.pause());
                self.ready_pending.set_value(true);
                element.set_current_time(seconds);
            }
            PlayerStep::Load {
                item_id,
                entry,
                position,
            } => {
                if self
                    .item_id
                    .with_value(|shown| shown.as_deref() != Some(&item_id))
                {
                    return FollowOutcome::OpenItem(PendingLoad {
                        item_id,
                        entry,
                        position,
                    });
                }
                // The same item again (repeat one, a queue of one).
                drop(element.pause());
                self.ready_pending.set_value(true);
                element.set_current_time(position);
            }
            PlayerStep::Stop => {
                drop(element.pause());
                return FollowOutcome::Stop;
            }
        }
        FollowOutcome::Done
    }

    /// The element can play (`canplay`, `seeked`): a report the group
    /// waits for.
    pub fn can_play(self, element: &HtmlMediaElement) {
        if !self.is_active() || !self.ready_pending.get_value() || element.seeking() {
            return;
        }
        self.ready_pending.set_value(false);
        self.buffering.set_value(false);
        drop(element.pause());
        report(ReportKind::Ready, element);
    }

    /// The element stalls (`waiting`).
    pub fn waiting(self, element: &HtmlMediaElement) {
        if self.is_active() && !self.ready_pending.get_value() && !element.paused() {
            self.buffering.set_value(true);
            report(ReportKind::Buffering, element);
        }
    }

    /// Playback moved on (`timeupdate`): the speed follows the drift from
    /// the group; far off, the server is asked for a catch-up.
    pub fn keep_in_step(self, element: &HtmlMediaElement) {
        let Some(anchor) = self.anchor.get_value() else {
            return;
        };
        if element.paused() || element.seeking() || self.buffering.get_value() {
            return;
        }
        let now = browser_time::now();
        if now < anchor.at {
            return;
        }
        let drift = anchor.position_at(now) - element.current_time();
        let change = self
            .speed
            .try_update_value(|speed| speed.change(drift))
            .unwrap_or(SpeedChange::Rate(1.0));
        match change {
            SpeedChange::Rate(rate) => {
                if (element.playback_rate() - rate).abs() > f64::EPSILON {
                    element.set_playback_rate(rate);
                }
            }
            SpeedChange::CatchUp => {
                self.unanchor(element);
                report(ReportKind::Ready, element);
            }
        }
    }

    /// The element plays again (`playing`) after stalling.
    pub fn playing(self, element: &HtmlMediaElement) {
        if self.is_active() && self.buffering.get_value() {
            self.buffering.set_value(false);
            report(ReportKind::Ready, element);
        }
    }
}

/// The element's state for a report.
pub fn media_state(element: &HtmlMediaElement) -> MediaState {
    MediaState {
        position: element.current_time(),
        paused: element.paused(),
    }
}

fn report(kind: ReportKind, element: &HtmlMediaElement) {
    sync_play_link::request(GroupRequest::Report(kind, media_state(element)));
}
