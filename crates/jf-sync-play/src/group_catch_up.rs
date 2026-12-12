//! `Group` keeping late members in step while it plays (ADR 0064): a
//! member behind by more than its tolerance is sent, alone, to where the
//! group will be once it has loaded, then started when the group gets
//! there. Members that keep missing play on their own for a while.

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

use crate::Clock;
use crate::CommandKind;
use crate::Delivery;
use crate::Group;
use crate::Playback;
use crate::PlayerReport;
use crate::RequestKind;
use crate::SyncStatus;
use crate::Ticks;
use crate::group::MIN_NOTICE;
use crate::sync_play_settings;

/// A member ahead of the group is held paused at most this long; beyond
/// it, it is sent back.
const MAX_HOLD: TimeDelta = TimeDelta::seconds(5);

impl Group {
    /// A `Ready` while the group plays.
    pub(crate) fn ready_while_playing(
        &mut self,
        index: usize,
        report: &PlayerReport,
        clock: Clock,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let member = &self.members[index];
        let session_id = member.session_id.clone();
        match member.sync {
            SyncStatus::OnItsOwn { until } if now < until => {
                if !report.is_playing {
                    let unpause =
                        self.command(CommandKind::Unpause, now + MIN_NOTICE, report.position, now);
                    self.send(out, &session_id, unpause);
                }
                return;
            }
            // Its seek is under way; the paused report after it counts.
            SyncStatus::CatchingUp { .. } if report.is_playing => return,
            _ => {}
        }
        let position = member.position_at(report, now);
        let tolerance = member.tolerance();
        let load_time = member.load_time(now);
        if report.is_playing {
            let lag = clock.position_at(now) - position;
            if lag.abs() <= tolerance {
                self.members[index].sync = SyncStatus::InSync;
            } else {
                self.send_catch_up(index, now, out);
            }
            return;
        }
        // Loaded and paused at `position`: it starts when the group gets
        // there.
        let reach = clock.time_at(position);
        if reach >= now + MIN_NOTICE && reach <= now + MAX_HOLD {
            let member = &mut self.members[index];
            member.catch_up.hit(load_time);
            member.sync = SyncStatus::InSync;
            let unpause = self.command(CommandKind::Unpause, reach, position, now);
            self.send(out, &session_id, unpause);
            return;
        }
        let late = Ticks::from_time_delta(now - reach);
        if late.abs() <= tolerance {
            let member = &mut self.members[index];
            member.catch_up.hit(load_time);
            member.sync = SyncStatus::InSync;
            // Where the group is then, not where the member is: the
            // client plays the small difference away (or seeks).
            let start = now + MIN_NOTICE;
            let group_position = self.clamp(clock.position_at(start));
            let unpause = self.command(CommandKind::Unpause, start, group_position, now);
            self.send(out, &session_id, unpause);
            return;
        }
        let member = &mut self.members[index];
        let missed = late > Ticks::ZERO;
        if missed && member.catch_up.miss(load_time) {
            member.sync = SyncStatus::OnItsOwn {
                until: now + sync_play_settings::ON_ITS_OWN,
            };
            let unpause = self.command(CommandKind::Unpause, now + MIN_NOTICE, position, now);
            self.send(out, &session_id, unpause);
            return;
        }
        self.send_catch_up(index, now, out);
    }

    /// Sends the member alone to where the group will be after its lead.
    pub(crate) fn send_catch_up(
        &mut self,
        index: usize,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let Playback::Playing(clock) = self.playback else {
            return;
        };
        let member = &self.members[index];
        let lead = member.catch_up.lead(member.ping);
        let target = self.clamp(clock.position_at(now + lead));
        let session_id = member.session_id.clone();
        self.members[index].sync = SyncStatus::CatchingUp {
            target,
            sent_at: now,
        };
        let seek = self.command(CommandKind::Seek, now, target, now);
        self.send(out, &session_id, seek);
    }

    /// The timers of a playing group: stalls when waiting for everyone,
    /// catch-ups without an answer, members whose time on their own is
    /// up.
    pub(crate) fn tick_playing(&mut self, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        let Playback::Playing(clock) = self.playback else {
            return;
        };
        for index in 0..self.members.len() {
            let member = &mut self.members[index];
            if !member.is_active() {
                continue;
            }
            match member.sync {
                SyncStatus::Stalled { since }
                    if self.settings.wait_for_everyone
                        && now - since >= sync_play_settings::STALL_GRACE =>
                {
                    member.sync = SyncStatus::Loading { since };
                    let position = self.clamp(clock.position_at(now));
                    self.wait_for(position, sync_play_settings::LONG_WAIT, now, out);
                    self.send_state(RequestKind::Buffer, out);
                    return;
                }
                SyncStatus::CatchingUp { sent_at, .. }
                    if now - sent_at >= sync_play_settings::CATCH_UP_TIMEOUT =>
                {
                    if member.catch_up.miss(None) {
                        member.sync = SyncStatus::OnItsOwn {
                            until: now + sync_play_settings::ON_ITS_OWN,
                        };
                    } else {
                        self.send_catch_up(index, now, out);
                    }
                }
                SyncStatus::OnItsOwn { until } if now >= until => {
                    self.send_catch_up(index, now, out);
                }
                SyncStatus::InSync
                | SyncStatus::Loading { .. }
                | SyncStatus::Stalled { .. }
                | SyncStatus::CatchingUp { .. }
                | SyncStatus::OnItsOwn { .. } => {}
            }
        }
    }
}
