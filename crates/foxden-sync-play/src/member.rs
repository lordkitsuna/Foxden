//! `Member`: a session in a group, how well it follows the group, and
//! what its catch-ups taught the server (`CatchUp`).

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use uuid::Uuid;

use crate::PlayerReport;
use crate::SessionId;
use crate::Ticks;
use crate::sync_play_settings;

/// Who joins a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMember {
    pub session_id: SessionId,
    pub user_id: Uuid,
    pub user_name: String,
}

/// How a member follows the playing group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    InSync,
    /// Loading an item or a position the group asked for.
    Loading {
        since: DateTime<Utc>,
    },
    /// Buffering during playback.
    Stalled {
        since: DateTime<Utc>,
    },
    /// Sent a seek to `target` to catch up.
    CatchingUp {
        target: Ticks,
        sent_at: DateTime<Utc>,
    },
    /// Kept missing: plays unsynced for now.
    OnItsOwn {
        until: DateTime<Utc>,
    },
}

/// A member of a group.
#[derive(Debug, Clone)]
pub struct Member {
    pub session_id: SessionId,
    pub user_id: Uuid,
    pub user_name: String,
    /// Its round trip, as it reports it (`Ping`).
    pub ping: TimeDelta,
    /// False after `IgnoreWait`: its player stopped following.
    pub following: bool,
    /// Its session ended at this time; it may come back.
    pub gone_since: Option<DateTime<Utc>>,
    pub sync: SyncStatus,
    pub catch_up: CatchUp,
    /// Seeks sent while the group waited for it.
    pub corrections: u32,
    /// A queue change went to the group while its session was gone: its
    /// player does not know the queue (or the entry) the group plays.
    pub missed_queue: bool,
}

/// Jellyfin's `DefaultPing`, until the member reports its own.
const DEFAULT_PING: TimeDelta = TimeDelta::milliseconds(500);
/// The least position difference corrected.
const MIN_TOLERANCE: TimeDelta = TimeDelta::milliseconds(500);
const MAX_TOLERANCE: TimeDelta = TimeDelta::seconds(2);
/// A report's own time is not trusted beyond this distance from now.
const TRUSTED_CLOCK_SKEW: TimeDelta = TimeDelta::seconds(2);

impl Member {
    #[must_use]
    pub fn new(member: NewMember, sync: SyncStatus) -> Self {
        Self {
            session_id: member.session_id,
            user_id: member.user_id,
            user_name: member.user_name,
            ping: DEFAULT_PING,
            following: true,
            gone_since: None,
            sync,
            catch_up: CatchUp::default(),
            corrections: 0,
            missed_queue: false,
        }
    }

    /// Connected and following: the group waits for it and corrects it.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.following && self.gone_since.is_none()
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.gone_since.is_none()
    }

    /// How far from the group it may be: 500 ms, more on slow links.
    #[must_use]
    pub fn tolerance(&self) -> Ticks {
        let tolerance = (self.ping * 3 / 2).clamp(MIN_TOLERANCE, MAX_TOLERANCE);
        Ticks::from_time_delta(tolerance)
    }

    /// Where its player is at `now`, by its report. A report time far
    /// from the server's is replaced by half the round trip (Jellyfin
    /// takes no time at all then).
    #[must_use]
    pub fn position_at(&self, report: &PlayerReport, now: DateTime<Utc>) -> Ticks {
        if !report.is_playing {
            return report.position;
        }
        let mut elapsed = now - report.when;
        if elapsed.abs() > TRUSTED_CLOCK_SKEW {
            elapsed = self.ping / 2;
        }
        report.position + Ticks::from_time_delta(elapsed.max(TimeDelta::zero()))
    }

    /// How long its current load has taken, when it was asked to load.
    #[must_use]
    pub fn load_time(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        match self.sync {
            SyncStatus::Loading { since } => Some(now - since),
            SyncStatus::CatchingUp { sent_at, .. } => Some(now - sent_at),
            SyncStatus::InSync | SyncStatus::Stalled { .. } | SyncStatus::OnItsOwn { .. } => None,
        }
    }
}

/// What catching up taught: how long the member takes to load, and the
/// misses in a row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatchUp {
    load_time: Option<TimeDelta>,
    misses: u32,
}

/// The lead of a first catch-up, before any load was measured.
const FIRST_LEAD: TimeDelta = TimeDelta::seconds(3);
const MIN_LEAD: TimeDelta = TimeDelta::seconds(1);
const MAX_LEAD: TimeDelta = TimeDelta::seconds(30);
/// Spare time on top of the expected load.
const LEAD_MARGIN: TimeDelta = TimeDelta::milliseconds(250);

impl CatchUp {
    /// How far ahead of the group to send the member: its expected load
    /// time with a margin, more after misses.
    #[must_use]
    pub fn lead(&self, ping: TimeDelta) -> TimeDelta {
        let expected = self.load_time.map_or(FIRST_LEAD, |load| load * 5 / 4);
        let misses = i32::try_from(self.misses).unwrap_or(i32::MAX).min(4);
        let lead = (expected + ping + LEAD_MARGIN) * (2 + misses) / 2;
        lead.clamp(MIN_LEAD, MAX_LEAD)
    }

    /// The member made it in time.
    pub fn hit(&mut self, load_time: Option<TimeDelta>) {
        self.misses = 0;
        self.learn(load_time);
    }

    /// The member arrived too late; true when it should play on its own
    /// for a while.
    pub fn miss(&mut self, load_time: Option<TimeDelta>) -> bool {
        self.learn(load_time);
        self.misses += 1;
        if self.misses >= sync_play_settings::MISSES_ALLOWED {
            self.misses = 0;
            return true;
        }
        false
    }

    fn learn(&mut self, load_time: Option<TimeDelta>) {
        let Some(sample) = load_time.filter(|sample| *sample > TimeDelta::zero()) else {
            return;
        };
        self.load_time = Some(match self.load_time {
            Some(known) => (known + sample) / 2,
            None => sample,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lead_follows_load_times_and_misses() {
        let mut catch_up = CatchUp::default();
        let ping = TimeDelta::milliseconds(100);
        assert_eq!(catch_up.lead(ping), TimeDelta::milliseconds(3350));
        catch_up.hit(Some(TimeDelta::seconds(2)));
        assert_eq!(catch_up.lead(ping), TimeDelta::milliseconds(2850));
        assert!(!catch_up.miss(Some(TimeDelta::seconds(4))), "a first miss");
        // Learned (2 + 4) / 2 = 3 s: 3.75 + 0.35, half again for the miss.
        assert_eq!(catch_up.lead(ping), TimeDelta::milliseconds(6150));
        assert!(!catch_up.miss(None), "a second miss");
        assert!(catch_up.miss(None), "the third: on its own");
    }

    #[test]
    fn report_times_far_off_are_not_trusted() {
        let member = Member::new(
            NewMember {
                session_id: SessionId::new("a"),
                user_id: Uuid::nil(),
                user_name: "a".to_owned(),
            },
            SyncStatus::InSync,
        );
        let now = DateTime::from_timestamp(1_000, 0).expect("a valid time");
        let mut report = PlayerReport {
            when: now - TimeDelta::seconds(1),
            position: Ticks::from_millis(5_000),
            is_playing: true,
            playlist_item_id: crate::PlaylistItemId::new_random(),
        };
        assert_eq!(member.position_at(&report, now), Ticks::from_millis(6_000));
        report.when = now - TimeDelta::seconds(30);
        assert_eq!(
            member.position_at(&report, now),
            Ticks::from_millis(5_250),
            "half the default round trip"
        );
        report.is_playing = false;
        assert_eq!(member.position_at(&report, now), report.position);
    }
}
