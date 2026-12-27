//! `PlaybackSession`: the reports of one playback, as jellyfin-web sends
//! them: start, progress every 10 s (on the clock, paused too) and on
//! pause, stop (keep-alive, so it survives leaving the page) and, for a
//! transcode, its end (`DELETE Videos/ActiveEncodings`). Each carries the
//! play method, source and stream indexes of the current plan.

use leptos::html::Video;
use leptos::prelude::*;

use crate::browser_api::Delivery;
use crate::browser_time;
use crate::playback_info::PlayMethod;
use crate::playback_info::PlaybackPlan;
use crate::playback_report;
use crate::playback_report::PlaybackEvent;
use crate::playback_report::PlaybackReport;
use crate::player::PlaybackTarget;
use crate::utc_time::UtcTime;

/// The reports of one playback.
#[derive(Debug, Clone, Copy)]
pub struct PlaybackSession {
    video: NodeRef<Video>,
    /// The player's position, for media the element does not play
    /// (a desktop app's mpv).
    position: RwSignal<f64>,
    plan: RwSignal<Option<PlaybackPlan>>,
    started: StoredValue<bool>,
    /// When the last report went, on the browser's clock.
    last_report: StoredValue<UtcTime>,
}

impl PlaybackSession {
    pub fn new(
        video: NodeRef<Video>,
        position: RwSignal<f64>,
        plan: RwSignal<Option<PlaybackPlan>>,
    ) -> Self {
        Self {
            video,
            position,
            plan,
            started: StoredValue::new(false),
            last_report: StoredValue::new(UtcTime(f64::NEG_INFINITY)),
        }
    }

    fn position(self) -> f64 {
        match self.video.get_untracked() {
            Some(element) if !element.current_src().is_empty() => element.current_time(),
            _ => self.position.get_untracked(),
        }
    }

    /// Playback began or went on after a pause.
    pub fn played(self, target: &PlaybackTarget) {
        if self.started.get_value() {
            self.report(target, PlaybackEvent::Progress { paused: false });
        } else {
            self.started.set_value(true);
            self.report(target, PlaybackEvent::Start);
        }
    }

    /// Whether the element is paused (a seek while paused moves the
    /// position too); mpv's positions come while it plays.
    fn is_paused(self) -> bool {
        match self.video.get_untracked() {
            Some(element) if !element.current_src().is_empty() => element.paused(),
            _ => false,
        }
    }

    /// The position moved: a progress report when one is due
    /// (`playback_report::REPORT_INTERVAL`).
    pub fn tick(self, target: &PlaybackTarget) {
        self.heartbeat(target, self.is_paused());
    }

    /// The report timer (every `playback_report::REPORT_INTERVAL`): a
    /// progress report when one is due, paused or not, which keeps the
    /// server's transcode and session alive.
    pub fn heartbeat(self, target: &PlaybackTarget, paused: bool) {
        if self.started.get_value()
            && playback_report::is_due(self.last_report.get_value(), browser_time::now())
        {
            self.report(target, PlaybackEvent::Progress { paused });
        }
    }

    /// Playback ended (or the page is left): the stop report, and the
    /// transcode ended (jellyfin-web's `stopActiveEncodings`).
    pub fn stop(self, target: &PlaybackTarget) {
        if !self.started.get_value() {
            return;
        }
        self.started.set_value(false);
        self.report(target, PlaybackEvent::Stop);
        let Some(plan) = self.plan.get_untracked() else {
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

    pub fn report(self, target: &PlaybackTarget, event: PlaybackEvent) {
        let Some(plan) = self.plan.get_untracked().filter(|_| target.reports) else {
            return;
        };
        // Progress only between a start and a stop: stopping pauses the
        // element, whose pause report would otherwise come after the stop
        // and show the item playing again.
        if matches!(event, PlaybackEvent::Progress { .. }) && !self.started.get_value() {
            return;
        }
        let position = self.position();
        self.last_report.set_value(browser_time::now());
        PlaybackReport::new(target.item_id.clone(), &plan, position, event)
            .send(&target.api, event);
    }
}
