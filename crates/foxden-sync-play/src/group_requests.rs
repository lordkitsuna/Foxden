//! `Group::handle`: the requests of members (Jellyfin's group states'
//! `HandleRequest`s). Deliberate playback changes apply to the whole
//! group; a member's own buffering and readiness only to that member
//! while the group plays (`group_catch_up`).

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

use crate::Clock;
use crate::CommandKind;
use crate::Delivery;
use crate::Group;
use crate::Message;
use crate::Playback;
use crate::PlayerReport;
use crate::PlaylistItemId;
use crate::QueueMode;
use crate::QueueUpdateReason;
use crate::Request;
use crate::RequestKind;
use crate::SessionId;
use crate::SyncStatus;
use crate::Ticks;
use crate::Waiting;
use crate::sync_play_settings;

/// The longest round trip taken from a report.
const MAX_PING: TimeDelta = TimeDelta::seconds(10);

impl Group {
    /// Applies a member's request; nothing for a session not in the
    /// group.
    pub fn handle(
        &mut self,
        session_id: &SessionId,
        request: Request,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let Some(index) = self.member_index(session_id) else {
            return;
        };
        match request {
            Request::Ping(round_trip) => {
                self.members[index].ping = round_trip.clamp(TimeDelta::zero(), MAX_PING);
            }
            Request::IgnoreWait(ignore) => self.ignore_wait(index, ignore, now, out),
            Request::Play {
                items,
                index,
                start,
            } => {
                if self.queue.replace(&items, index) {
                    self.load_item(start, QueueUpdateReason::NewPlaylist, now, out);
                }
            }
            Request::SetPlaylistItem(id) => {
                let known = self
                    .queue
                    .entries()
                    .iter()
                    .any(|entry| entry.playlist_item_id == id);
                if known && self.queue.play_entry(id) {
                    self.load_item(Ticks::ZERO, QueueUpdateReason::SetCurrentItem, now, out);
                }
            }
            Request::NextItem(id) => self.step(id, true, now, out),
            Request::PreviousItem(id) => self.step(id, false, now, out),
            Request::RemoveFromPlaylist {
                ids,
                clear_playlist,
                clear_playing_item,
            } => self.remove(&ids, clear_playlist, clear_playing_item, now, out),
            Request::MovePlaylistItem { id, new_index } => {
                if self.queue.move_entry(id, new_index) {
                    self.send_queue(QueueUpdateReason::MoveItem, now, out);
                }
            }
            Request::Queue { items, mode } => {
                if self.queue.add(&items, mode) {
                    let reason = match mode {
                        QueueMode::Queue => QueueUpdateReason::Queue,
                        QueueMode::QueueNext => QueueUpdateReason::QueueNext,
                    };
                    self.send_queue(reason, now, out);
                }
            }
            Request::SetRepeatMode(mode) => {
                self.queue.set_repeat_mode(mode);
                self.send_queue(QueueUpdateReason::RepeatMode, now, out);
            }
            Request::SetShuffleMode(mode) => {
                self.queue.set_shuffle_mode(mode);
                self.send_queue(QueueUpdateReason::ShuffleMode, now, out);
            }
            Request::Unpause => self.unpause(session_id, now, out),
            Request::Pause => self.pause(session_id, now, out),
            Request::Stop => self.stop(session_id, now, out),
            Request::Seek(position) => self.seek(session_id, position, now, out),
            Request::Buffer(report) => self.buffer(index, &report, now, out),
            Request::Ready(report) => self.ready(index, &report, now, out),
        }
    }

    fn send_queue(
        &mut self,
        reason: QueueUpdateReason,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let snapshot = self.snapshot(reason, now);
        self.send_to_all(out, &snapshot);
        // The members gone now miss it (`send_to_all` skips them); the
        // others have the whole queue again.
        for member in &mut self.members {
            member.missed_queue = !member.is_connected();
        }
    }

    /// A new playing item (or the same from the start): every member
    /// loads it, then the group plays.
    fn load_item(
        &mut self,
        start: Ticks,
        reason: QueueUpdateReason,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        self.playback = Playback::Waiting(Waiting {
            position: self.clamp(start),
            resume: true,
            deadline: now + self.first_wait(),
        });
        for member in &mut self.members {
            member.sync = SyncStatus::Loading { since: now };
            member.corrections = 0;
        }
        self.send_queue(reason, now, out);
    }

    /// `NextItem` and `PreviousItem`, only from a member playing the
    /// current entry (the first of several at an item's end wins).
    fn step(
        &mut self,
        current: PlaylistItemId,
        forward: bool,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if self.queue.playing_id() != Some(current) {
            return;
        }
        let (moved, reason) = if forward {
            (self.queue.play_next(), QueueUpdateReason::NextItem)
        } else {
            (self.queue.play_previous(), QueueUpdateReason::PreviousItem)
        };
        if moved {
            self.load_item(Ticks::ZERO, reason, now, out);
        }
    }

    /// `RemoveFromPlaylist`: when the playing entry goes, the group stops
    /// or loads the one now playing.
    fn remove(
        &mut self,
        ids: &[PlaylistItemId],
        clear_playlist: bool,
        clear_playing_item: bool,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let playing_removed = if clear_playlist {
            self.queue.clear(clear_playing_item);
            clear_playing_item
        } else {
            self.queue.remove(ids)
        };
        if !playing_removed {
            self.send_queue(QueueUpdateReason::RemoveItems, now, out);
            return;
        }
        if self.queue.playing().is_none() {
            self.playback = Playback::Idle {
                position: Ticks::ZERO,
            };
            self.send_queue(QueueUpdateReason::RemoveItems, now, out);
            let stop = self.command(CommandKind::Stop, now, Ticks::ZERO, now);
            self.send_to_all(out, &stop);
            return;
        }
        let resume = match self.playback {
            Playback::Playing(_) => true,
            Playback::Waiting(waiting) => waiting.resume,
            Playback::Idle { .. } | Playback::Paused { .. } => false,
        };
        self.load_item(Ticks::ZERO, QueueUpdateReason::RemoveItems, now, out);
        if let Playback::Waiting(waiting) = &mut self.playback {
            waiting.resume = resume;
        }
    }

    fn ignore_wait(
        &mut self,
        index: usize,
        ignore: bool,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let member = &mut self.members[index];
        member.following = !ignore;
        if ignore {
            self.check_waiting(now, out);
        } else if !matches!(self.playback, Playback::Idle { .. }) {
            member.sync = SyncStatus::Loading { since: now };
        }
    }

    /// The Stop command, to one member (requests that make no sense
    /// while idle get it, as in Jellyfin).
    fn send_stop(&self, session_id: &SessionId, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        let position = self.playback.position_at(now);
        let stop = self.command(CommandKind::Stop, now, position, now);
        self.send(out, session_id, stop);
    }

    fn unpause(&mut self, session_id: &SessionId, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        match self.playback {
            Playback::Idle { .. } => {
                if self.queue.playing().is_some() {
                    self.load_item(Ticks::ZERO, QueueUpdateReason::NewPlaylist, now, out);
                } else {
                    self.send_stop(session_id, now, out);
                }
            }
            Playback::Paused { position } => {
                self.start_playing(position, RequestKind::Unpause, now, out)
            }
            Playback::Playing(clock) => {
                let unpause = self.command(CommandKind::Unpause, clock.at, clock.position, now);
                self.send(out, session_id, unpause);
            }
            Playback::Waiting(waiting) if waiting.resume => {
                // Forced: the members still loading catch up.
                self.start_playing(waiting.position, RequestKind::Unpause, now, out);
            }
            Playback::Waiting(mut waiting) => {
                waiting.resume = true;
                self.playback = Playback::Waiting(waiting);
                self.send_state(RequestKind::Unpause, out);
            }
        }
    }

    fn pause(&mut self, session_id: &SessionId, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        match self.playback {
            Playback::Idle { .. } => self.send_stop(session_id, now, out),
            Playback::Playing(clock) => {
                let position = self.clamp(clock.position_at(now));
                self.playback = Playback::Paused { position };
                for member in &mut self.members {
                    if !matches!(member.sync, SyncStatus::Loading { .. }) {
                        member.sync = SyncStatus::InSync;
                    }
                }
                let pause = self.command(CommandKind::Pause, now, position, now);
                self.send_to_all(out, &pause);
                self.send_state(RequestKind::Pause, out);
            }
            Playback::Paused { position } => {
                let pause = self.command(CommandKind::Pause, now, position, now);
                self.send(out, session_id, pause);
            }
            Playback::Waiting(mut waiting) => {
                waiting.resume = false;
                self.playback = Playback::Waiting(waiting);
                self.send_state(RequestKind::Pause, out);
            }
        }
    }

    fn stop(&mut self, session_id: &SessionId, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        if matches!(self.playback, Playback::Idle { .. }) {
            self.send_stop(session_id, now, out);
            return;
        }
        let position = self.clamp(self.playback.position_at(now));
        self.playback = Playback::Idle { position };
        for member in &mut self.members {
            member.sync = SyncStatus::InSync;
        }
        let stop = self.command(CommandKind::Stop, now, position, now);
        self.send_to_all(out, &stop);
    }

    fn seek(
        &mut self,
        session_id: &SessionId,
        position: Ticks,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let resume = match self.playback {
            Playback::Idle { .. } => {
                self.send_stop(session_id, now, out);
                return;
            }
            Playback::Playing(_) => true,
            Playback::Paused { .. } => false,
            Playback::Waiting(waiting) => waiting.resume,
        };
        let position = self.clamp(position);
        self.playback = Playback::Waiting(Waiting {
            position,
            resume,
            deadline: now + self.first_wait(),
        });
        for member in &mut self.members {
            member.sync = SyncStatus::Loading { since: now };
            member.corrections = 0;
        }
        let seek = self.command(CommandKind::Seek, now, position, now);
        self.send_to_all(out, &seek);
        self.send_state(RequestKind::Seek, out);
    }

    /// The member plays another entry: it is told the current one.
    fn wrong_item(
        &mut self,
        index: usize,
        report: &PlayerReport,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) -> bool {
        if self.queue.playing_id() == Some(report.playlist_item_id) {
            return false;
        }
        self.members[index].sync = SyncStatus::Loading { since: now };
        self.members[index].missed_queue = false;
        let session_id = self.members[index].session_id.clone();
        let snapshot = self.snapshot(QueueUpdateReason::SetCurrentItem, now);
        self.send(out, &session_id, snapshot);
        true
    }

    fn buffer(
        &mut self,
        index: usize,
        report: &PlayerReport,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let session_id = self.members[index].session_id.clone();
        if matches!(self.playback, Playback::Idle { .. }) {
            self.send_stop(&session_id, now, out);
            return;
        }
        if self.wrong_item(index, report, now, out) {
            return;
        }
        let member = &mut self.members[index];
        match self.playback {
            Playback::Idle { .. } => {}
            Playback::Playing(_) => {
                if member.sync == SyncStatus::InSync {
                    member.sync = SyncStatus::Stalled { since: now };
                }
            }
            Playback::Paused { position } => {
                if report.is_playing {
                    let pause = self.command(CommandKind::Pause, now, position, now);
                    self.send(out, &session_id, pause);
                }
            }
            Playback::Waiting(waiting) => {
                if member.sync == SyncStatus::InSync {
                    member.sync = SyncStatus::Loading { since: now };
                }
                if !waiting.resume {
                    let pause = self.command(CommandKind::Pause, now, waiting.position, now);
                    self.send(out, &session_id, pause);
                }
            }
        }
    }

    fn ready(
        &mut self,
        index: usize,
        report: &PlayerReport,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let session_id = self.members[index].session_id.clone();
        if matches!(self.playback, Playback::Idle { .. }) {
            self.send_stop(&session_id, now, out);
            return;
        }
        if self.wrong_item(index, report, now, out) || !self.members[index].following {
            return;
        }
        match self.playback {
            Playback::Idle { .. } => {}
            Playback::Paused { position } => {
                let member = &mut self.members[index];
                member.sync = SyncStatus::InSync;
                let off = (report.position - position).abs() > member.tolerance();
                if report.is_playing || off {
                    let pause = self.command(CommandKind::Pause, now, position, now);
                    self.send(out, &session_id, pause);
                }
            }
            Playback::Waiting(waiting) => {
                self.ready_while_waiting(index, report, waiting, now, out)
            }
            Playback::Playing(clock) => self.ready_while_playing(index, report, clock, now, out),
        }
    }

    /// `WaitingGroupState` with a `Ready`: a member far from the wait's
    /// position is sent there (three times at most); once every member is
    /// ready, the group goes on.
    fn ready_while_waiting(
        &mut self,
        index: usize,
        report: &PlayerReport,
        waiting: Waiting,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let member = &mut self.members[index];
        let session_id = member.session_id.clone();
        let delay = waiting.position - member.position_at(report, now);
        let far = delay.abs() > member.tolerance();
        if !report.is_playing && far && member.corrections < sync_play_settings::CORRECTIONS_ALLOWED
        {
            member.corrections += 1;
            member.sync = SyncStatus::Loading { since: now };
            let seek = self.command(CommandKind::Seek, now, waiting.position, now);
            self.send(out, &session_id, seek);
            return;
        }
        member.sync = SyncStatus::InSync;
        if self.is_waiting_for_others(waiting, now) {
            if waiting.resume {
                // Paused at the wait's position, when it gets there.
                let when = now + delay.max(Ticks::ZERO).to_time_delta();
                let pause = self.command(CommandKind::Pause, when, waiting.position, now);
                self.send(out, &session_id, pause);
            }
            return;
        }
        let playing_behind = report.is_playing && delay > Ticks::ZERO;
        let catching_up = playing_behind.then_some(delay.to_time_delta());
        self.finish_waiting(
            waiting,
            catching_up.map(|delay| (session_id, delay)),
            now,
            out,
        );
    }

    /// Whether the group still waits: members are loading, and the
    /// deadline has not passed with someone ready.
    pub(crate) fn is_waiting_for_others(&self, waiting: Waiting, now: DateTime<Utc>) -> bool {
        let mut loading = false;
        let mut ready = false;
        for member in &self.members {
            if member.is_active() {
                loading |= matches!(member.sync, SyncStatus::Loading { .. });
                ready |= member.sync == SyncStatus::InSync;
            }
        }
        loading && !(now >= waiting.deadline && ready)
    }

    /// Ends a wait that has nothing left to wait for.
    pub(crate) fn check_waiting(&mut self, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        let Playback::Waiting(waiting) = self.playback else {
            return;
        };
        let anyone_ready = self
            .members
            .iter()
            .any(|member| member.is_active() && member.sync == SyncStatus::InSync);
        if anyone_ready && !self.is_waiting_for_others(waiting, now) {
            self.finish_waiting(waiting, None, now, out);
        }
    }

    /// The wait is over: the group plays (or pauses) at its position. A
    /// member still playing towards it (`recovering`: its session and how
    /// far behind) sets the start when that is later than the usual
    /// delay and within 5 s, as in Jellyfin.
    fn finish_waiting(
        &mut self,
        waiting: Waiting,
        recovering: Option<(SessionId, TimeDelta)>,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if !waiting.resume {
            self.playback = Playback::Paused {
                position: waiting.position,
            };
            let pause = self.command(CommandKind::Pause, now, waiting.position, now);
            self.send_to_all(out, &pause);
            self.send_state(RequestKind::Ready, out);
            return;
        }
        let start_delay = self.start_delay();
        let recovering =
            recovering.filter(|(_, delay)| *delay > start_delay && *delay <= TimeDelta::seconds(5));
        match recovering {
            Some((session_id, delay)) => {
                let at = now + delay;
                self.playback = Playback::Playing(Clock {
                    position: waiting.position,
                    at,
                });
                let unpause = self.command(CommandKind::Unpause, at, waiting.position, now);
                self.send_to_others(out, &session_id, &unpause);
                self.send_state(RequestKind::Ready, out);
            }
            None => self.start_playing(waiting.position, RequestKind::Ready, now, out),
        }
    }

    /// Plays from `position` after the start delay.
    pub(crate) fn start_playing(
        &mut self,
        position: Ticks,
        reason: RequestKind,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let at = now + self.start_delay();
        self.playback = Playback::Playing(Clock { position, at });
        let unpause = self.command(CommandKind::Unpause, at, position, now);
        self.send_to_all(out, &unpause);
        self.send_state(reason, out);
    }

    pub(crate) fn send_state(&self, reason: RequestKind, out: &mut Vec<Delivery>) {
        let update = Message::StateUpdate {
            state: self.playback.state(),
            reason,
        };
        self.send_to_all(out, &update);
    }
}
