//! `Group`: a SyncPlay group (Jellyfin's `Group` and its states). This
//! file holds its members and what it sends; `group_requests` handles
//! requests and `group_catch_up` keeps late members in step (ADR 0064).
//! Nothing here does I/O: every call takes the time and fills `out` with
//! the messages to send.

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::ItemId;
use uuid::Uuid;

use crate::Command;
use crate::CommandKind;
use crate::Delivery;
use crate::GroupId;
use crate::GroupInfo;
use crate::Member;
use crate::Message;
use crate::NewMember;
use crate::PlayQueue;
use crate::Playback;
use crate::QueueSnapshot;
use crate::QueueUpdateReason;
use crate::QueuedItem;
use crate::SessionId;
use crate::SyncPlaySettings;
use crate::SyncStatus;
use crate::Ticks;
use crate::Waiting;
use crate::sync_play_settings;

/// A group of members playing the same queue together.
#[derive(Debug, Clone)]
pub struct Group {
    pub(crate) id: GroupId,
    pub(crate) name: String,
    pub(crate) queue: PlayQueue,
    pub(crate) members: Vec<Member>,
    pub(crate) playback: Playback,
    pub(crate) settings: SyncPlaySettings,
    /// The last queue snapshot's time; each new one is later.
    last_snapshot: Option<DateTime<Utc>>,
}

/// What its creator was playing, which the group takes over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorPlayback {
    pub items: Vec<QueuedItem>,
    pub index: usize,
    pub position: Ticks,
    pub is_paused: bool,
}

/// The fewest milliseconds between a command's sending and its time.
pub(crate) const MIN_NOTICE: TimeDelta = TimeDelta::milliseconds(100);
const MIN_START_DELAY: TimeDelta = TimeDelta::milliseconds(500);
const MAX_START_DELAY: TimeDelta = TimeDelta::seconds(2);

/// The most characters of a group's name kept: the name goes to every
/// member and is listed to others (Jellyfin keeps any length).
pub const MAX_GROUP_NAME_CHARACTERS: usize = 256;

impl Group {
    /// A group named `name`, cut to [`MAX_GROUP_NAME_CHARACTERS`].
    #[must_use]
    pub fn new(id: GroupId, name: &str, settings: SyncPlaySettings) -> Self {
        Self {
            id,
            name: name.chars().take(MAX_GROUP_NAME_CHARACTERS).collect(),
            queue: PlayQueue::default(),
            members: Vec::new(),
            playback: Playback::Idle {
                position: Ticks::ZERO,
            },
            settings,
            last_snapshot: None,
        }
    }

    /// `CreateGroup`: `creator` joins; the group takes over what it plays.
    pub fn create(
        &mut self,
        creator: NewMember,
        playing: Option<&CreatorPlayback>,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if let Some(playing) = playing
            && self.queue.replace(&playing.items, playing.index)
        {
            self.playback = Playback::Waiting(Waiting {
                position: self.clamp(playing.position),
                resume: !playing.is_paused,
                deadline: now + self.first_wait(),
            });
        }
        self.join(creator, now, out);
    }

    #[must_use]
    pub const fn id(&self) -> GroupId {
        self.id
    }

    #[must_use]
    pub const fn queue(&self) -> &PlayQueue {
        &self.queue
    }

    #[must_use]
    pub const fn playback(&self) -> &Playback {
        &self.playback
    }

    #[must_use]
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    #[must_use]
    pub fn has_member(&self, session_id: &SessionId) -> bool {
        self.member_index(session_id).is_some()
    }

    /// The users of its members, each once.
    #[must_use]
    pub fn user_ids(&self) -> Vec<Uuid> {
        let mut users = Vec::new();
        for member in &self.members {
            if !users.contains(&member.user_id) {
                users.push(member.user_id);
            }
        }
        users
    }

    /// The items of its queue (to check a user may see them).
    #[must_use]
    pub fn item_ids(&self) -> Vec<ItemId> {
        let mut items = Vec::new();
        for entry in self.queue.entries() {
            items.push(entry.item_id);
        }
        items
    }

    pub fn set_settings(&mut self, settings: SyncPlaySettings) {
        self.settings = settings;
    }

    /// `GetInfo`.
    #[must_use]
    pub fn info(&self, now: DateTime<Utc>) -> GroupInfo {
        let mut participants: Vec<String> = Vec::new();
        for member in &self.members {
            if !participants.contains(&member.user_name) {
                participants.push(member.user_name.clone());
            }
        }
        GroupInfo {
            id: self.id,
            name: self.name.clone(),
            state: self.playback.state(),
            participants,
            last_updated_at: now,
        }
    }

    /// `SessionJoin`: the joiner learns the group and loads its item; the
    /// others go on (unless waiting for everyone).
    ///
    /// A session already in the group (a reloaded page) is told the group
    /// again, keeping what was learned about it; the others hear nothing.
    pub fn join(&mut self, member: NewMember, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        let session_id = member.session_id.clone();
        let sync = match self.playback {
            Playback::Idle { .. } => SyncStatus::InSync,
            Playback::Waiting(_) | Playback::Paused { .. } | Playback::Playing(_) => {
                SyncStatus::Loading { since: now }
            }
        };
        if let Some(index) = self.member_index(&session_id) {
            let known = &mut self.members[index];
            known.gone_since = None;
            known.sync = sync;
            // Told the queue below (an idle group's comes when it plays).
            known.missed_queue = false;
            let info = self.info(now);
            self.send(out, &session_id, Message::GroupJoined(info));
        } else {
            let name = member.user_name.clone();
            self.members.push(Member::new(member, sync));
            let info = self.info(now);
            self.send(out, &session_id, Message::GroupJoined(info));
            self.send_to_others(out, &session_id, &Message::UserJoined(name));
            if let Playback::Playing(clock) = self.playback
                && self.settings.wait_for_everyone
            {
                let position = self.clamp(clock.position_at(now));
                self.wait_for(position, sync_play_settings::LONG_WAIT, now, out);
            }
        }
        match self.playback {
            Playback::Idle { position } => {
                let stop = self.command(CommandKind::Stop, now, position, now);
                self.send(out, &session_id, stop);
            }
            Playback::Waiting(_) | Playback::Paused { .. } | Playback::Playing(_) => {
                let snapshot = self.snapshot(QueueUpdateReason::NewPlaylist, now);
                self.send(out, &session_id, snapshot);
            }
        }
    }

    /// `SessionLeave`; false for a session not in the group.
    pub fn leave(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) -> bool {
        let Some(index) = self.member_index(session_id) else {
            return false;
        };
        let member = self.members.remove(index);
        self.send(out, session_id, Message::GroupLeft);
        self.send_to_others(out, session_id, &Message::UserLeft(member.user_name));
        self.check_waiting(now, out);
        true
    }

    /// The member's session ended; it stays for `DISCONNECT_GRACE`.
    pub fn disconnect(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if let Some(index) = self.member_index(session_id) {
            self.members[index].gone_since = Some(now);
            self.check_waiting(now, out);
        }
    }

    /// The member's session is back: it is told where the group is. One
    /// that missed a queue change is told the queue instead, as a member
    /// joining again is, and loads it: clients ignore commands for an
    /// entry they do not know.
    pub fn reconnect(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        let Some(index) = self.member_index(session_id) else {
            return;
        };
        if self.members[index].gone_since.take().is_none() {
            return;
        }
        let missed_queue = std::mem::take(&mut self.members[index].missed_queue);
        match self.playback {
            Playback::Idle { position } => {
                let stop = self.command(CommandKind::Stop, now, position, now);
                self.send(out, session_id, stop);
            }
            Playback::Waiting(_) | Playback::Paused { .. } | Playback::Playing(_)
                if missed_queue =>
            {
                self.members[index].sync = SyncStatus::Loading { since: now };
                let snapshot = self.snapshot(QueueUpdateReason::NewPlaylist, now);
                self.send(out, session_id, snapshot);
            }
            Playback::Paused { position } => {
                self.members[index].sync = SyncStatus::InSync;
                let pause = self.command(CommandKind::Pause, now, position, now);
                self.send(out, session_id, pause);
            }
            Playback::Waiting(waiting) => {
                self.members[index].sync = SyncStatus::Loading { since: now };
                let seek = self.command(CommandKind::Seek, now, waiting.position, now);
                self.send(out, session_id, seek);
            }
            Playback::Playing(_) => {
                if self.members[index].sync != SyncStatus::InSync {
                    self.send_catch_up(index, now, out);
                }
            }
        }
    }

    /// Timers: waits that end, members gone too long; the sessions
    /// removed.
    pub fn tick(&mut self, now: DateTime<Utc>, out: &mut Vec<Delivery>) -> Vec<SessionId> {
        let mut removed = Vec::new();
        let mut index = 0;
        while index < self.members.len() {
            let gone_since = self.members[index].gone_since;
            if gone_since.is_some_and(|since| now - since >= sync_play_settings::DISCONNECT_GRACE) {
                let member = self.members.remove(index);
                self.send_to_others(
                    out,
                    &member.session_id,
                    &Message::UserLeft(member.user_name),
                );
                removed.push(member.session_id);
            } else {
                index += 1;
            }
        }
        self.check_waiting(now, out);
        self.tick_playing(now, out);
        removed
    }

    pub(crate) fn member_index(&self, session_id: &SessionId) -> Option<usize> {
        self.members
            .iter()
            .position(|member| member.session_id == *session_id)
    }

    /// `SanitizePositionTicks`: within the playing item (when its length
    /// is known; Jellyfin clamps to 0 then).
    pub(crate) fn clamp(&self, position: Ticks) -> Ticks {
        let position = position.max(Ticks::ZERO);
        match self.queue.playing().and_then(|entry| entry.run_time) {
            Some(run_time) if run_time > Ticks::ZERO => position.min(run_time),
            _ => position,
        }
    }

    pub(crate) fn first_wait(&self) -> TimeDelta {
        if self.settings.wait_for_everyone {
            sync_play_settings::LONG_WAIT
        } else {
            sync_play_settings::FIRST_LOAD_WAIT
        }
    }

    /// How long before an unpause takes effect: twice the slowest round
    /// trip of the members in step, within 0.5 to 2 s.
    pub(crate) fn start_delay(&self) -> TimeDelta {
        let mut slowest = TimeDelta::zero();
        for member in &self.members {
            if member.is_active() && member.sync == SyncStatus::InSync {
                slowest = slowest.max(member.ping);
            }
        }
        (slowest * 2).clamp(MIN_START_DELAY, MAX_START_DELAY)
    }

    /// The group pauses at `position` until every member is ready (or
    /// `wait` passes); the ones in step are paused there.
    pub(crate) fn wait_for(
        &mut self,
        position: Ticks,
        wait: TimeDelta,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        self.playback = Playback::Waiting(Waiting {
            position,
            resume: true,
            deadline: now + wait,
        });
        let pause = self.command(CommandKind::Pause, now, position, now);
        for member in &self.members {
            if member.is_connected() && member.sync == SyncStatus::InSync {
                out.push(self.delivery(&member.session_id, pause.clone()));
            }
        }
    }

    /// A command for the playing entry.
    pub(crate) fn command(
        &self,
        kind: CommandKind,
        when: DateTime<Utc>,
        position: Ticks,
        now: DateTime<Utc>,
    ) -> Message {
        Message::Command(Command {
            kind,
            playlist_item_id: self.queue.playing_id(),
            when,
            position,
            emitted_at: now,
        })
    }

    /// `GetPlayQueueUpdate`, stamped with its sending time and the
    /// position then (Jellyfin pairs the time of the last queue change
    /// with the current position, which clients count twice).
    pub(crate) fn snapshot(&mut self, reason: QueueUpdateReason, now: DateTime<Utc>) -> Message {
        let last_update = match self.last_snapshot {
            Some(last) if last >= now => last + TimeDelta::milliseconds(1),
            _ => now,
        };
        self.last_snapshot = Some(last_update);
        Message::PlayQueue(QueueSnapshot {
            reason,
            last_update,
            entries: self.queue.entries().to_vec(),
            playing_index: self.queue.playing_index(),
            start_position: self.playback.position_at(now),
            is_playing: matches!(self.playback, Playback::Playing(_)),
            shuffle_mode: self.queue.shuffle_mode(),
            repeat_mode: self.queue.repeat_mode(),
        })
    }

    pub(crate) fn delivery(&self, session_id: &SessionId, message: Message) -> Delivery {
        Delivery {
            session_id: session_id.clone(),
            group_id: Some(self.id),
            message,
        }
    }

    pub(crate) fn send(&self, out: &mut Vec<Delivery>, session_id: &SessionId, message: Message) {
        out.push(self.delivery(session_id, message));
    }

    /// To every connected member.
    pub(crate) fn send_to_all(&self, out: &mut Vec<Delivery>, message: &Message) {
        for member in &self.members {
            if member.is_connected() {
                out.push(self.delivery(&member.session_id, message.clone()));
            }
        }
    }

    pub(crate) fn send_to_others(
        &self,
        out: &mut Vec<Delivery>,
        except: &SessionId,
        message: &Message,
    ) {
        for member in &self.members {
            if member.is_connected() && member.session_id != *except {
                out.push(self.delivery(&member.session_id, message.clone()));
            }
        }
    }
}
