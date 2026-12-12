//! `GroupMessage`: the SyncPlay messages of the server's WebSocket
//! (`SyncPlayCommand`, `SyncPlayGroupUpdate`), read into the client's
//! own types (docs/wire-format.md, "SyncPlay").

use leptos::serde_json;
use leptos::serde_json::Value;
use serde::Deserialize;

use crate::music_queue::Repeat;
use crate::utc_time::UtcTime;

/// A command's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Unpause,
    Pause,
    Stop,
    Seek,
}

/// A timed command (`SendCommand`).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupCommand {
    pub kind: CommandKind,
    /// The queue entry it is for (`PlaylistItemId`).
    pub entry: String,
    /// When to act, on the server's clock.
    pub when: UtcTime,
    /// Where, in ticks.
    pub position_ticks: i64,
    /// When the server sent it.
    pub emitted_at: UtcTime,
}

/// One entry of the group's queue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct QueueEntry {
    pub item_id: String,
    pub playlist_item_id: String,
}

/// A `PlayQueue` update.
#[derive(Debug, Clone, PartialEq)]
pub struct QueueUpdate {
    /// `NewPlaylist`, `SetCurrentItem`, `NextItem`, ...
    pub reason: String,
    pub last_update: UtcTime,
    pub entries: Vec<QueueEntry>,
    pub playing_index: Option<usize>,
    /// The playing entry's position at `last_update`, in ticks.
    pub start_position_ticks: i64,
    pub is_playing: bool,
    /// `ShuffleMode` is `Shuffle`.
    pub shuffled: bool,
    pub repeat: Repeat,
}

impl QueueUpdate {
    pub fn playing(&self) -> Option<&QueueEntry> {
        self.entries.get(self.playing_index?)
    }
}

/// What a joined group is.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinedGroup {
    pub group_id: String,
    pub name: String,
    pub participants: Vec<String>,
    /// Commands emitted before this are not for us.
    pub joined_at: UtcTime,
}

/// A SyncPlay message.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupMessage {
    Command(GroupCommand),
    Joined(JoinedGroup),
    UserJoined(String),
    UserLeft(String),
    Left,
    Queue(QueueUpdate),
    /// `Idle`, `Waiting`, `Paused` or `Playing`.
    State(String),
    NotInGroup,
    GroupDoesNotExist,
    LibraryAccessDenied,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CommandData {
    command: String,
    #[serde(default)]
    playlist_item_id: String,
    when: String,
    #[serde(default)]
    position_ticks: i64,
    emitted_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GroupInfoData {
    group_id: String,
    group_name: String,
    #[serde(default)]
    participants: Vec<String>,
    last_updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QueueData {
    reason: String,
    last_update: String,
    #[serde(default)]
    playlist: Vec<QueueEntry>,
    playing_item_index: i64,
    #[serde(default)]
    start_position_ticks: i64,
    #[serde(default)]
    is_playing: bool,
    #[serde(default)]
    shuffle_mode: String,
    #[serde(default)]
    repeat_mode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StateData {
    state: String,
}

impl GroupMessage {
    /// The message in a socket text, if it is a SyncPlay one we know.
    pub fn read(text: &str) -> Option<Self> {
        let message: Value = serde_json::from_str(text).ok()?;
        let data = message.get("Data")?;
        match message.get("MessageType")?.as_str()? {
            "SyncPlayCommand" => read_command(data).map(Self::Command),
            "SyncPlayGroupUpdate" => read_update(data),
            _ => None,
        }
    }
}

fn read_command(data: &Value) -> Option<GroupCommand> {
    let data = CommandData::deserialize(data).ok()?;
    let kind = match data.command.as_str() {
        "Unpause" => CommandKind::Unpause,
        "Pause" => CommandKind::Pause,
        "Stop" => CommandKind::Stop,
        "Seek" => CommandKind::Seek,
        _ => return None,
    };
    Some(GroupCommand {
        kind,
        entry: data.playlist_item_id,
        when: UtcTime::parse(&data.when)?,
        position_ticks: data.position_ticks,
        emitted_at: UtcTime::parse(&data.emitted_at)?,
    })
}

fn read_update(update: &Value) -> Option<GroupMessage> {
    let data = update.get("Data").unwrap_or(&Value::Null);
    let text = || data.as_str().map(str::to_owned);
    let message = match update.get("Type")?.as_str()? {
        "GroupJoined" => {
            let info = GroupInfoData::deserialize(data).ok()?;
            GroupMessage::Joined(JoinedGroup {
                group_id: info.group_id,
                name: info.group_name,
                participants: info.participants,
                joined_at: UtcTime::parse(&info.last_updated_at)?,
            })
        }
        "UserJoined" => GroupMessage::UserJoined(text()?),
        "UserLeft" => GroupMessage::UserLeft(text()?),
        "GroupLeft" => GroupMessage::Left,
        "PlayQueue" => {
            let queue = QueueData::deserialize(data).ok()?;
            GroupMessage::Queue(QueueUpdate {
                reason: queue.reason,
                last_update: UtcTime::parse(&queue.last_update)?,
                entries: queue.playlist,
                playing_index: usize::try_from(queue.playing_item_index).ok(),
                start_position_ticks: queue.start_position_ticks,
                is_playing: queue.is_playing,
                shuffled: queue.shuffle_mode == "Shuffle",
                repeat: match queue.repeat_mode.as_str() {
                    "RepeatAll" => Repeat::All,
                    "RepeatOne" => Repeat::One,
                    _ => Repeat::Off,
                },
            })
        }
        "StateUpdate" => GroupMessage::State(StateData::deserialize(data).ok()?.state),
        "NotInGroup" => GroupMessage::NotInGroup,
        "GroupDoesNotExist" => GroupMessage::GroupDoesNotExist,
        "LibraryAccessDenied" => GroupMessage::LibraryAccessDenied,
        _ => return None,
    };
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_commands_and_updates() {
        let command = r#"{"MessageType":"SyncPlayCommand","MessageId":"x","Data":{"GroupId":"g","PlaylistItemId":"e1",
            "When":"2026-12-11T20:00:01.5000000Z","PositionTicks":20000000,"Command":"Unpause",
            "EmittedAt":"2026-12-11T20:00:00.0000000Z"}}"#;
        let Some(GroupMessage::Command(command)) = GroupMessage::read(command) else {
            panic!("a command");
        };
        assert_eq!(command.kind, CommandKind::Unpause);
        assert_eq!(command.when - command.emitted_at, 1500.0);
        assert_eq!(command.position_ticks, 20_000_000);

        let queue = r#"{"MessageType":"SyncPlayGroupUpdate","Data":{"GroupId":"g","Type":"PlayQueue","Data":{
            "Reason":"NewPlaylist","LastUpdate":"2026-12-11T20:00:00Z","Playlist":[{"ItemId":"i1","PlaylistItemId":"e1"}],
            "PlayingItemIndex":0,"StartPositionTicks":0,"IsPlaying":false,"ShuffleMode":"Shuffle","RepeatMode":"RepeatOne"}}}"#;
        let Some(GroupMessage::Queue(queue)) = GroupMessage::read(queue) else {
            panic!("a queue");
        };
        assert_eq!(
            queue.playing().map(|entry| entry.item_id.as_str()),
            Some("i1")
        );
        assert!(queue.shuffled);
        assert_eq!(queue.repeat, Repeat::One);

        let empty = r#"{"MessageType":"SyncPlayGroupUpdate","Data":{"GroupId":"g","Type":"PlayQueue","Data":{
            "Reason":"RemoveItems","LastUpdate":"2026-12-11T20:00:00Z","Playlist":[],"PlayingItemIndex":-1}}}"#;
        let Some(GroupMessage::Queue(empty)) = GroupMessage::read(empty) else {
            panic!("a queue");
        };
        assert_eq!(empty.playing(), None, "-1 is no entry");

        let joined = r#"{"MessageType":"SyncPlayGroupUpdate","Data":{"GroupId":"g","Type":"UserJoined","Data":"bea"}}"#;
        assert_eq!(
            GroupMessage::read(joined),
            Some(GroupMessage::UserJoined("bea".to_owned()))
        );
        assert_eq!(
            GroupMessage::read(r#"{"MessageType":"KeepAlive"}"#),
            None,
            "not SyncPlay"
        );
    }
}
