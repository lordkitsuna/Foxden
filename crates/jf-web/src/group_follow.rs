//! `GroupFollow`: the video player in a SyncPlay group (P21.3c, ADR
//! 0064). The group's steps drive the media element (timed plays and
//! pauses on the browser's clock, seeks); the element's events become
//! the member's reports: ready once an entry or a seek can play,
//! buffering while it stalls, ready again (playing) when it resumes.
//! While it plays, it keeps to where the group is (the last start's
//! anchor) by speed (`SpeedCorrection`), or asks for a catch-up.
//! The media is a `GroupMedia`: an `<audio>` or `<video>` element, or a
//! desktop app's mpv (P21.4), which says nothing when a seek is done:
//! there, ready is the position reaching the target (or a timeout).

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

/// How long mpv may take to show that it reached a seek's target before
/// the member reports ready anyway, in milliseconds.
const READY_TIMEOUT: i32 = 2000;

/// How near the target a position counts as reached, in seconds.
const REACHED: f64 = 0.5;

/// What a group's steps drive.
pub trait GroupMedia: Clone + 'static {
    /// Seconds.
    fn position(&self) -> f64;
    fn is_paused(&self) -> bool;
    fn is_seeking(&self) -> bool;
    fn play(&self);
    fn pause(&self);
    fn seek(&self, seconds: f64);
    fn set_rate(&self, rate: f64);
    /// Whether a done seek is announced (`seeked`); otherwise ready is the
    /// position reaching the target.
    fn announces_seeks(&self) -> bool;
}

impl GroupMedia for HtmlMediaElement {
    fn position(&self) -> f64 {
        self.current_time()
    }

    fn is_paused(&self) -> bool {
        self.paused()
    }

    fn is_seeking(&self) -> bool {
        self.seeking()
    }

    fn play(&self) {
        drop(HtmlMediaElement::play(self));
    }

    fn pause(&self) {
        drop(HtmlMediaElement::pause(self));
    }

    fn seek(&self, seconds: f64) {
        self.set_current_time(seconds);
    }

    fn set_rate(&self, rate: f64) {
        self.set_playback_rate(rate);
    }

    fn announces_seeks(&self) -> bool {
        true
    }
}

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
    /// The speed set last.
    rate: StoredValue<f64>,
    /// Where a seek or load whose end is not announced goes.
    target: StoredValue<Option<f64>>,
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
            rate: StoredValue::new(1.0),
            target: StoredValue::new(None),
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
    fn unanchor(self, media: &impl GroupMedia) {
        self.anchor.set_value(None);
        self.speed.set_value(SpeedCorrection::default());
        self.change_rate(media, 1.0);
    }

    fn change_rate(self, media: &impl GroupMedia, rate: f64) {
        if (self.rate.get_value() - rate).abs() > f64::EPSILON {
            self.rate.set_value(rate);
            media.set_rate(rate);
        }
    }

    /// `media` goes to `seconds` without announcing when it gets there:
    /// ready once its position does (`reached`), or after a while.
    pub fn expect_at(self, media: &impl GroupMedia, seconds: f64) {
        self.target.set_value(Some(seconds));
        let generation = self.generation.get_value();
        let media = media.clone();
        leptos::task::spawn_local(async move {
            browser_time::sleep(READY_TIMEOUT).await;
            if self.generation.try_get_value() == Some(generation) && self.ready_pending.get_value()
            {
                self.target.set_value(None);
                self.can_play(&media);
            }
        });
    }

    /// `media`'s position moved, or it paused: ready if it reached the
    /// target.
    pub fn reached(self, media: &impl GroupMedia) {
        let Some(target) = self.target.get_value() else {
            return;
        };
        if (media.position() - target).abs() <= REACHED {
            self.target.set_value(None);
            self.can_play(media);
        }
    }

    fn next_generation(self) -> u32 {
        let generation = self.generation.get_value().wrapping_add(1);
        self.generation.set_value(generation);
        generation
    }

    /// Does `step` on `media`.
    pub fn step(self, media: &impl GroupMedia, step: PlayerStep) -> FollowOutcome {
        let generation = self.next_generation();
        self.target.set_value(None);
        if !matches!(step, PlayerStep::Seek(_) | PlayerStep::PlayAt { .. }) {
            self.unanchor(media);
        }
        match step {
            PlayerStep::Seek(seconds) => media.seek(seconds),
            PlayerStep::Pause => media.pause(),
            PlayerStep::PlayAt { at, position } => {
                self.anchor.set_value(Some(Anchor { at, position }));
                let media = media.clone();
                leptos::task::spawn_local(async move {
                    browser_time::sleep_until(at).await;
                    if self.generation.try_get_value() == Some(generation) {
                        media.play();
                    }
                });
            }
            PlayerStep::PauseAt { at, position } => {
                let media = media.clone();
                leptos::task::spawn_local(async move {
                    browser_time::sleep_until(at).await;
                    if self.generation.try_get_value() == Some(generation) {
                        media.pause();
                        media.seek(position);
                    }
                });
            }
            PlayerStep::SeekAndReport(seconds) => self.seek_and_report(media, seconds),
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
                self.seek_and_report(media, position);
            }
            PlayerStep::Stop => {
                media.pause();
                return FollowOutcome::Stop;
            }
        }
        FollowOutcome::Done
    }

    /// Paused at `seconds`; ready once it can play there.
    fn seek_and_report(self, media: &impl GroupMedia, seconds: f64) {
        media.pause();
        self.ready_pending.set_value(true);
        media.seek(seconds);
        if !media.announces_seeks() {
            self.expect_at(media, seconds);
        }
    }

    /// The media can play (`canplay`, `seeked`, the target reached): a
    /// report the group waits for.
    pub fn can_play(self, media: &impl GroupMedia) {
        if !self.is_active() || !self.ready_pending.get_value() || media.is_seeking() {
            return;
        }
        self.ready_pending.set_value(false);
        self.buffering.set_value(false);
        self.target.set_value(None);
        media.pause();
        let state = MediaState {
            position: media.position(),
            paused: true,
        };
        sync_play_link::request(GroupRequest::Report(ReportKind::Ready, state));
    }

    /// The media stalls (`waiting`, mpv's `buffering`).
    pub fn waiting(self, media: &impl GroupMedia) {
        if self.is_active() && !self.ready_pending.get_value() && !media.is_paused() {
            self.buffering.set_value(true);
            report(ReportKind::Buffering, media);
        }
    }

    /// Playback moved on (`timeupdate`): the speed follows the drift from
    /// the group; far off, the server is asked for a catch-up.
    pub fn keep_in_step(self, media: &impl GroupMedia) {
        let Some(anchor) = self.anchor.get_value() else {
            return;
        };
        if media.is_paused() || media.is_seeking() || self.buffering.get_value() {
            return;
        }
        let now = browser_time::now();
        if now < anchor.at {
            return;
        }
        let drift = anchor.position_at(now) - media.position();
        let change = self
            .speed
            .try_update_value(|speed| speed.change(drift))
            .unwrap_or(SpeedChange::Rate(1.0));
        match change {
            SpeedChange::Rate(rate) => self.change_rate(media, rate),
            SpeedChange::CatchUp => {
                self.unanchor(media);
                report(ReportKind::Ready, media);
            }
        }
    }

    /// The media plays again (`playing`) after stalling.
    pub fn playing(self, media: &impl GroupMedia) {
        if self.is_active() && self.buffering.get_value() {
            self.buffering.set_value(false);
            report(ReportKind::Ready, media);
        }
    }
}

/// The media's state for a report.
pub fn media_state(media: &impl GroupMedia) -> MediaState {
    MediaState {
        position: media.position(),
        paused: media.is_paused(),
    }
}

fn report(kind: ReportKind, media: &impl GroupMedia) {
    sync_play_link::request(GroupRequest::Report(kind, media_state(media)));
}
