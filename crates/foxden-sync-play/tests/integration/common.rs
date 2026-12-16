//! A clock, a group of named sessions, and what each was sent.

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_sync_play::Command;
use foxden_sync_play::CommandKind;
use foxden_sync_play::Delivery;
use foxden_sync_play::GroupId;
use foxden_sync_play::Message;
use foxden_sync_play::NewMember;
use foxden_sync_play::PlayerReport;
use foxden_sync_play::PlaylistItemId;
use foxden_sync_play::QueuedItem;
use foxden_sync_play::Request;
use foxden_sync_play::SessionId;
use foxden_sync_play::SyncPlayGroups;
use foxden_sync_play::SyncPlaySettings;
use foxden_sync_play::Ticks;
use uuid::Uuid;

pub struct Room {
    pub groups: SyncPlayGroups,
    pub now: DateTime<Utc>,
    pub group: Option<GroupId>,
    /// Everything sent since the last `take`.
    pub sent: Vec<Delivery>,
}

pub fn session(name: &str) -> SessionId {
    SessionId::new(name)
}

pub fn member(name: &str) -> NewMember {
    NewMember {
        session_id: session(name),
        user_id: Uuid::from_u128(u128::from(name.as_bytes()[0])),
        user_name: name.to_owned(),
    }
}

pub fn seconds(seconds: i64) -> Ticks {
    Ticks::from_millis(seconds * 1000)
}

impl Room {
    /// `a` creates a group the others join.
    pub fn new(settings: SyncPlaySettings, names: &[&str]) -> Self {
        let mut room = Self {
            groups: SyncPlayGroups::new(settings),
            now: DateTime::from_timestamp(1_800_000_000, 0).expect("a valid time"),
            group: None,
            sent: Vec::new(),
        };
        let info = room.groups.create(
            member(names[0]),
            "movie night",
            None,
            room.now,
            &mut room.sent,
        );
        room.group = Some(info.id);
        for name in &names[1..] {
            room.groups
                .join(info.id, member(name), room.now, &mut room.sent);
        }
        room.sent.clear();
        room
    }

    /// Everyone playing a two-hour film from the start, ready.
    pub fn playing(settings: SyncPlaySettings, names: &[&str]) -> Self {
        let mut room = Self::new(settings, names);
        room.request(
            names[0],
            Request::Play {
                items: vec![QueuedItem {
                    item_id: ItemId::from_uuid(Uuid::from_u128(1)),
                    run_time: Some(seconds(7200)),
                }],
                index: 0,
                start: Ticks::ZERO,
            },
        );
        for name in names {
            room.ready(name, Ticks::ZERO, false);
        }
        room.pass(TimeDelta::seconds(2));
        room.sent.clear();
        room
    }

    pub fn pass(&mut self, time: TimeDelta) {
        self.now += time;
        self.groups.tick(self.now, &mut self.sent);
    }

    pub fn request(&mut self, name: &str, request: Request) {
        self.groups
            .handle(&session(name), request, self.now, &mut self.sent);
    }

    pub fn playing_entry(&self) -> PlaylistItemId {
        self.groups
            .group_of(&session("a"))
            .and_then(|group| group.queue().playing_id())
            .expect("an entry plays")
    }

    pub fn report(&self, position: Ticks, is_playing: bool) -> PlayerReport {
        PlayerReport {
            when: self.now,
            position,
            is_playing,
            playlist_item_id: self.playing_entry(),
        }
    }

    pub fn ready(&mut self, name: &str, position: Ticks, is_playing: bool) {
        let report = self.report(position, is_playing);
        self.request(name, Request::Ready(report));
    }

    pub fn buffering(&mut self, name: &str, position: Ticks) {
        let report = self.report(position, true);
        self.request(name, Request::Buffer(report));
    }

    /// What `name` was sent since the last `clear`.
    pub fn take(&mut self, name: &str) -> Vec<Message> {
        let mut messages = Vec::new();
        for delivery in &self.sent {
            if delivery.session_id == session(name) {
                messages.push(delivery.message.clone());
            }
        }
        messages
    }

    pub fn clear(&mut self) {
        self.sent.clear();
    }

    /// The group's position now.
    pub fn position(&self) -> Ticks {
        let group = self.groups.group_of(&session("a")).expect("a group");
        group.playback().position_at(self.now)
    }
}

/// The commands among `messages`.
pub fn commands(messages: &[Message]) -> Vec<Command> {
    let mut commands = Vec::new();
    for message in messages {
        if let Message::Command(command) = message {
            commands.push(*command);
        }
    }
    commands
}

/// The only command among `messages`, of `kind`.
pub fn only_command(messages: &[Message], kind: CommandKind) -> Command {
    let commands = commands(messages);
    assert_eq!(commands.len(), 1, "one command: {messages:?}");
    assert_eq!(commands[0].kind, kind, "{messages:?}");
    commands[0]
}
