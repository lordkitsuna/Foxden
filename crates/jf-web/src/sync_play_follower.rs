//! `SyncPlayFollower`: what the player does for each SyncPlay message
//! (P21.3a, ADR 0064). Commands are timed on the server's clock and
//! turned into steps on the browser's: seek, play or pause now or at a
//! moment, load an entry. As jellyfin-web, commands sent before this
//! browser joined, repeated, or for another queue entry (but `Stop`)
//! are ignored. The server keeps the group in step; the player trims
//! what is left (a few hundred milliseconds after a catch-up) by playing
//! slightly faster or slower (`SpeedCorrection`), and asks the server
//! for a catch-up when it drifts further.

use serde::Serialize;

use crate::clock_sync::ClockSync;
use crate::group_message::CommandKind;
use crate::group_message::GroupCommand;
use crate::group_message::JoinedGroup;
use crate::group_message::QueueUpdate;
use crate::utc_time::UtcTime;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Closer than this, the media element is not moved (a seek costs a
/// rebuffer; jellyfin-web uses the same 400 ms).
const SEEK_TOLERANCE: f64 = 0.4;
/// Drift (seconds) from which the speed is corrected, and to which.
const CORRECT_FROM: f64 = 0.05;
const CORRECT_TO: f64 = 0.02;
/// The most the speed changes (8 %: pitch is kept, barely noticed).
const MAX_SPEED_CHANGE: f64 = 0.08;
/// Seconds of drift corrected per second, per second of drift.
const CORRECTION_GAIN: f64 = 0.5;
/// Further off than this, the server's catch-up is asked for.
const DRIFT_LIMIT: f64 = 2.0;

/// The media element now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaState {
    /// Seconds into the entry.
    pub position: f64,
    pub paused: bool,
}

/// One thing for the player to do.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerStep {
    /// Move to this many seconds.
    Seek(f64),
    Pause,
    /// Start playing at browser moment `at` (at once if it passed), from
    /// where the group is at `position` seconds then.
    PlayAt {
        at: UtcTime,
        position: f64,
    },
    /// Pause at this browser moment, then move to `position` seconds.
    PauseAt {
        at: UtcTime,
        position: f64,
    },
    /// Pause, move to this many seconds, and report ready (paused) once
    /// there: how the server sends a member ahead to catch up.
    SeekAndReport(f64),
    /// Open the entry, paused at `position` seconds, and report ready
    /// once it can play.
    Load {
        item_id: String,
        entry: String,
        position: f64,
    },
    /// The group stopped, or its queue emptied.
    Stop,
}

/// Which report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    /// `POST /SyncPlay/Ready`.
    Ready,
    /// `POST /SyncPlay/Buffering`.
    Buffering,
}

impl ReportKind {
    pub fn path(self) -> &'static str {
        match self {
            Self::Ready => "SyncPlay/Ready",
            Self::Buffering => "SyncPlay/Buffering",
        }
    }
}

/// The body of a Ready or Buffering report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlayerReport {
    /// The moment of the position, on the server's clock.
    pub when: String,
    pub position_ticks: i64,
    pub is_playing: bool,
    pub playlist_item_id: String,
}

/// The follower's memory of the group.
#[derive(Debug, Clone, Default)]
pub struct SyncPlayFollower {
    joined_at: Option<UtcTime>,
    /// The queue entry this browser plays.
    entry: Option<String>,
    last_queue: Option<UtcTime>,
    last_command: Option<GroupCommand>,
}

impl SyncPlayFollower {
    pub fn joined(&mut self, group: &JoinedGroup) {
        *self = Self {
            joined_at: Some(group.joined_at),
            ..Self::default()
        };
    }

    pub fn left(&mut self) {
        *self = Self::default();
    }

    pub fn is_joined(&self) -> bool {
        self.joined_at.is_some()
    }

    /// The queue entry this browser plays.
    pub fn entry(&self) -> Option<&str> {
        self.entry.as_deref()
    }

    /// The step for a queue update: a new entry to open, the queue
    /// emptied, or nothing (an update older than the last, or the same
    /// entry going on).
    pub fn queue(
        &mut self,
        update: &QueueUpdate,
        now: UtcTime,
        clock: &ClockSync,
    ) -> Option<PlayerStep> {
        if !self.is_joined()
            || self
                .last_queue
                .is_some_and(|last| update.last_update <= last)
        {
            return None;
        }
        self.last_queue = Some(update.last_update);
        let Some(playing) = update.playing() else {
            return self.entry.take().map(|_| PlayerStep::Stop);
        };
        // A move to an entry starts it, even the same one again (repeat
        // one; jellyfin-web's `onPlayQueueUpdate`).
        let moved = matches!(
            update.reason.as_str(),
            "NewPlaylist" | "SetCurrentItem" | "NextItem" | "PreviousItem"
        );
        let is_new = moved || self.entry.as_deref() != Some(&playing.playlist_item_id);
        if !is_new {
            return None;
        }
        self.entry = Some(playing.playlist_item_id.clone());
        self.last_command = None;
        let mut position = ticks_to_seconds(update.start_position_ticks);
        if update.is_playing {
            position += (clock.to_server(now) - update.last_update).max(0.0) / 1000.0;
        }
        Some(PlayerStep::Load {
            item_id: playing.item_id.clone(),
            entry: playing.playlist_item_id.clone(),
            position,
        })
    }

    /// The steps for a command.
    pub fn command(
        &mut self,
        command: &GroupCommand,
        now: UtcTime,
        clock: &ClockSync,
        media: MediaState,
    ) -> Vec<PlayerStep> {
        let Some(joined_at) = self.joined_at else {
            return Vec::new();
        };
        let for_us =
            command.kind == CommandKind::Stop || self.entry.as_deref() == Some(&command.entry);
        if command.emitted_at < joined_at || !for_us || self.last_command.as_ref() == Some(command)
        {
            return Vec::new();
        }
        self.last_command = Some(command.clone());
        let at = clock.to_local(command.when);
        let position = ticks_to_seconds(command.position_ticks);
        let far = |target: f64| (media.position - target).abs() > SEEK_TOLERANCE;
        match command.kind {
            CommandKind::Unpause if at > now => {
                let mut steps = Vec::new();
                if far(position) {
                    steps.push(PlayerStep::Seek(position));
                }
                steps.push(PlayerStep::PlayAt { at, position });
                steps
            }
            CommandKind::Unpause => {
                // Late (a slow socket): where the group is now.
                let target = position + (now - at) / 1000.0;
                let mut steps = Vec::new();
                if far(target) {
                    steps.push(PlayerStep::Seek(target));
                }
                steps.push(PlayerStep::PlayAt {
                    at: now,
                    position: target,
                });
                steps
            }
            CommandKind::Pause if at > now => vec![PlayerStep::PauseAt { at, position }],
            CommandKind::Pause => {
                let mut steps = vec![PlayerStep::Pause];
                if far(position) {
                    steps.push(PlayerStep::Seek(position));
                }
                steps
            }
            CommandKind::Seek => vec![PlayerStep::SeekAndReport(position)],
            CommandKind::Stop => {
                self.entry = None;
                vec![PlayerStep::Stop]
            }
        }
    }

    /// A report of the media element at `now`, for the entry this
    /// browser plays (none without one).
    pub fn report(
        &self,
        media: MediaState,
        now: UtcTime,
        clock: &ClockSync,
    ) -> Option<PlayerReport> {
        Some(PlayerReport {
            when: clock.to_server(now).to_iso(),
            position_ticks: seconds_to_ticks(media.position),
            is_playing: !media.paused,
            playlist_item_id: self.entry.clone()?,
        })
    }
}

/// What to do about drift from the group.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpeedChange {
    /// Play at this rate (1.0: in step).
    Rate(f64),
    /// Too far off: ask the server for a catch-up.
    CatchUp,
}

/// The playing member's speed correction, with hysteresis: it starts
/// past `CORRECT_FROM` of drift and runs until within `CORRECT_TO`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpeedCorrection {
    correcting: bool,
}

impl SpeedCorrection {
    /// The speed for `drift` seconds (positive: behind the group).
    pub fn change(&mut self, drift: f64) -> SpeedChange {
        if drift.abs() > DRIFT_LIMIT {
            self.correcting = false;
            return SpeedChange::CatchUp;
        }
        if drift.abs() > CORRECT_FROM {
            self.correcting = true;
        } else if drift.abs() < CORRECT_TO {
            self.correcting = false;
        }
        if !self.correcting {
            return SpeedChange::Rate(1.0);
        }
        let change = (drift * CORRECTION_GAIN).clamp(-MAX_SPEED_CHANGE, MAX_SPEED_CHANGE);
        SpeedChange::Rate(1.0 + change)
    }
}

pub fn ticks_to_seconds(ticks: i64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "ticks of a film fit an f64")]
    let ticks = ticks as f64;
    ticks / TICKS_PER_SECOND
}

pub fn seconds_to_ticks(seconds: f64) -> i64 {
    #[expect(clippy::cast_possible_truncation, reason = "a position in ticks")]
    let ticks = (seconds * TICKS_PER_SECOND).round() as i64;
    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::clock_sync::ClockSample;
    use crate::group_message::QueueEntry;
    use crate::music_queue::Repeat;

    /// The server's clock runs 10 s ahead of the browser's.
    const OFFSET: f64 = 10_000.0;

    fn clock() -> ClockSync {
        let mut clock = ClockSync::default();
        clock.add(ClockSample {
            sent: UtcTime(0.0),
            server_received: UtcTime(OFFSET + 10.0),
            server_answered: UtcTime(OFFSET + 10.0),
            received: UtcTime(20.0),
        });
        clock
    }

    fn joined() -> SyncPlayFollower {
        let mut follower = SyncPlayFollower::default();
        follower.joined(&JoinedGroup {
            group_id: "g".to_owned(),
            name: "film".to_owned(),
            participants: vec!["ada".to_owned()],
            joined_at: UtcTime(OFFSET + 1000.0),
        });
        follower
    }

    fn queue(entry: &str, at: f64, playing: bool) -> QueueUpdate {
        QueueUpdate {
            reason: "NewPlaylist".to_owned(),
            last_update: UtcTime(OFFSET + at),
            entries: vec![QueueEntry {
                item_id: format!("item-{entry}"),
                playlist_item_id: entry.to_owned(),
            }],
            playing_index: Some(0),
            start_position_ticks: 600_000_000,
            is_playing: playing,
            shuffled: false,
            repeat: Repeat::Off,
        }
    }

    fn command(kind: CommandKind, entry: &str, when: f64, seconds: i64) -> GroupCommand {
        GroupCommand {
            kind,
            entry: entry.to_owned(),
            when: UtcTime(OFFSET + when),
            position_ticks: seconds * 10_000_000,
            emitted_at: UtcTime(OFFSET + 2000.0),
        }
    }

    const PAUSED_AT_60: MediaState = MediaState {
        position: 60.0,
        paused: true,
    };

    #[test]
    fn a_new_queue_opens_its_entry_where_the_group_is() {
        let mut follower = joined();
        let clock = clock();
        let step = follower.queue(&queue("e1", 2000.0, true), UtcTime(3000.0), &clock);
        assert_eq!(
            step,
            Some(PlayerStep::Load {
                item_id: "item-e1".to_owned(),
                entry: "e1".to_owned(),
                position: 61.0,
            }),
            "one second played since the update"
        );
        assert_eq!(
            follower.queue(&queue("e1", 2000.0, true), UtcTime(3000.0), &clock),
            None,
            "seen"
        );
        let mut same = queue("e1", 2500.0, false);
        same.reason = "RepeatMode".to_owned();
        assert_eq!(
            follower.queue(&same, UtcTime(3000.0), &clock),
            None,
            "the same entry goes on"
        );
        let mut again = queue("e1", 2550.0, false);
        again.reason = "NextItem".to_owned();
        again.start_position_ticks = 0;
        assert_eq!(
            follower.queue(&again, UtcTime(3000.0), &clock),
            Some(PlayerStep::Load {
                item_id: "item-e1".to_owned(),
                entry: "e1".to_owned(),
                position: 0.0,
            }),
            "repeat one: the next entry is the same"
        );
        let mut empty = queue("e1", 2600.0, false);
        empty.playing_index = None;
        assert_eq!(
            follower.queue(&empty, UtcTime(3000.0), &clock),
            Some(PlayerStep::Stop)
        );
    }

    #[test]
    fn commands_become_steps_on_the_local_clock() {
        let mut follower = joined();
        let clock = clock();
        follower.queue(&queue("e1", 2000.0, false), UtcTime(2000.0), &clock);
        let start = command(CommandKind::Unpause, "e1", 3000.0, 60);
        assert_eq!(
            follower.command(&start, UtcTime(2500.0), &clock, PAUSED_AT_60),
            [PlayerStep::PlayAt {
                at: UtcTime(3000.0),
                position: 60.0,
            }],
            "in place: no seek"
        );
        assert_eq!(
            follower.command(&start, UtcTime(2500.0), &clock, PAUSED_AT_60),
            [],
            "a repeat"
        );

        let late = command(CommandKind::Unpause, "e1", 3100.0, 60);
        assert_eq!(
            follower.command(&late, UtcTime(5100.0), &clock, PAUSED_AT_60),
            [
                PlayerStep::Seek(62.0),
                PlayerStep::PlayAt {
                    at: UtcTime(5100.0),
                    position: 62.0,
                }
            ],
            "two seconds late: where the group is"
        );
        let pause = command(CommandKind::Pause, "e1", 6000.0, 70);
        assert_eq!(
            follower.command(&pause, UtcTime(5500.0), &clock, PAUSED_AT_60),
            [PlayerStep::PauseAt {
                at: UtcTime(6000.0),
                position: 70.0,
            }]
        );
        let seek = command(CommandKind::Seek, "e1", 6100.0, 300);
        assert_eq!(
            follower.command(&seek, UtcTime(6000.0), &clock, PAUSED_AT_60),
            [PlayerStep::SeekAndReport(300.0)]
        );
    }

    #[test]
    fn commands_not_for_this_browser_are_ignored() {
        let mut follower = joined();
        let clock = clock();
        let before_queue = command(CommandKind::Unpause, "e1", 3000.0, 0);
        assert_eq!(
            follower.command(&before_queue, UtcTime(0.0), &clock, PAUSED_AT_60),
            [],
            "no entry yet"
        );
        follower.queue(&queue("e1", 2000.0, false), UtcTime(2000.0), &clock);
        let mut old = command(CommandKind::Pause, "e1", 3000.0, 0);
        old.emitted_at = UtcTime(OFFSET + 500.0);
        assert_eq!(
            follower.command(&old, UtcTime(0.0), &clock, PAUSED_AT_60),
            [],
            "sent before joining"
        );
        let other = command(CommandKind::Pause, "e2", 3000.0, 0);
        assert_eq!(
            follower.command(&other, UtcTime(0.0), &clock, PAUSED_AT_60),
            [],
            "another entry"
        );
        let stop = command(CommandKind::Stop, "", 3000.0, 0);
        assert_eq!(
            follower.command(&stop, UtcTime(0.0), &clock, PAUSED_AT_60),
            [PlayerStep::Stop]
        );
        assert_eq!(follower.entry(), None);
    }

    #[test]
    fn small_drift_is_played_away() {
        let mut speed = SpeedCorrection::default();
        assert_eq!(speed.change(0.04), SpeedChange::Rate(1.0), "close enough");
        let SpeedChange::Rate(faster) = speed.change(0.3) else {
            panic!("a rate");
        };
        assert!(
            (faster - 1.08).abs() < 1e-9,
            "behind: faster, at most 8 %: {faster}"
        );
        let SpeedChange::Rate(slower) = speed.change(-0.03) else {
            panic!("a rate");
        };
        assert!(
            (slower - 0.985).abs() < 1e-9,
            "still correcting until within 20 ms: {slower}"
        );
        assert_eq!(speed.change(0.01), SpeedChange::Rate(1.0), "in step again");
        assert_eq!(
            speed.change(0.045),
            SpeedChange::Rate(1.0),
            "not yet past 50 ms"
        );
        assert_eq!(
            speed.change(-3.0),
            SpeedChange::CatchUp,
            "too far: the server's catch-up"
        );
    }

    #[test]
    fn reports_are_on_the_server_clock() {
        let mut follower = joined();
        let clock = clock();
        assert_eq!(
            follower.report(PAUSED_AT_60, UtcTime(0.0), &clock),
            None,
            "no entry"
        );
        follower.queue(&queue("e1", 2000.0, false), UtcTime(2000.0), &clock);
        let report = follower
            .report(PAUSED_AT_60, UtcTime(5000.0), &clock)
            .expect("a report");
        assert_eq!(report.when, UtcTime(OFFSET + 5000.0).to_iso());
        assert_eq!(report.position_ticks, 600_000_000);
        assert!(!report.is_playing, "paused");
        assert_eq!(report.playlist_item_id, "e1");
    }
}
