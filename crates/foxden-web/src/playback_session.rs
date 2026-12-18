//! `PlaybackSession`: the reports of one playback, as jellyfin-web sends
//! them: start, progress every 10 s and on pause, stop (keep-alive, so it
//! survives leaving the page) and, for a transcode, its end
//! (`DELETE Videos/ActiveEncodings`). Each carries the play method,
//! source and stream indexes of the current plan.

use leptos::html::Video;
use leptos::prelude::*;

use crate::browser_api::Delivery;
use crate::playback_info::PlayMethod;
use crate::playback_info::PlaybackPlan;
use crate::playback_report::PlaybackReport;
use crate::player::PlaybackTarget;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Seconds between progress reports while playing.
const REPORT_INTERVAL: f64 = 10.0;

/// The reports of one playback.
#[derive(Debug, Clone, Copy)]
pub struct PlaybackSession {
    video: NodeRef<Video>,
    /// The player's position, for media the element does not play
    /// (a desktop app's mpv).
    position: RwSignal<f64>,
    plan: RwSignal<Option<PlaybackPlan>>,
    started: StoredValue<bool>,
    last_report: StoredValue<f64>,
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
            last_report: StoredValue::new(f64::NEG_INFINITY),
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

    /// A progress report every `REPORT_INTERVAL` seconds of playback.
    pub fn tick(self, target: &PlaybackTarget) {
        if self.started.get_value()
            && self.position() - self.last_report.get_value() >= REPORT_INTERVAL
        {
            self.report(target, PlaybackEvent::Progress { paused: false });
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

/// A playback report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackEvent {
    Start,
    Progress { paused: bool },
    Stop,
}
