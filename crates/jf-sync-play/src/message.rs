//! `Message`: what the server tells a member (the `SyncPlayCommand` and
//! `SyncPlayGroupUpdate` WebSocket messages), and `Delivery`, a message
//! with its addressee.

use chrono::DateTime;
use chrono::Utc;

use crate::GroupId;
use crate::PlaylistItemId;
use crate::QueueEntry;
use crate::RepeatMode;
use crate::RequestKind;
use crate::SessionId;
use crate::ShuffleMode;
use crate::Ticks;

/// `GroupStateType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupState {
    Idle,
    Waiting,
    Paused,
    Playing,
}

/// `SendCommandType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Unpause,
    Pause,
    Stop,
    Seek,
}

/// `SendCommand`: do `kind` at `when` (server time), at `position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub kind: CommandKind,
    pub playlist_item_id: Option<PlaylistItemId>,
    pub when: DateTime<Utc>,
    pub position: Ticks,
    pub emitted_at: DateTime<Utc>,
}

/// `PlayQueueUpdateReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueUpdateReason {
    NewPlaylist,
    SetCurrentItem,
    RemoveItems,
    MoveItem,
    Queue,
    QueueNext,
    NextItem,
    PreviousItem,
    RepeatMode,
    ShuffleMode,
}

/// `PlayQueueUpdate`: the playlist and the group's position at
/// `last_update`, the time it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueSnapshot {
    pub reason: QueueUpdateReason,
    pub last_update: DateTime<Utc>,
    pub entries: Vec<QueueEntry>,
    pub playing_index: Option<usize>,
    pub start_position: Ticks,
    pub is_playing: bool,
    pub shuffle_mode: ShuffleMode,
    pub repeat_mode: RepeatMode,
}

/// `GroupInfoDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub id: GroupId,
    pub name: String,
    pub state: GroupState,
    /// The members' user names, each once.
    pub participants: Vec<String>,
    pub last_updated_at: DateTime<Utc>,
}

/// A message to a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Command(Command),
    GroupJoined(GroupInfo),
    /// A user's name.
    UserJoined(String),
    UserLeft(String),
    GroupLeft,
    StateUpdate {
        state: GroupState,
        reason: RequestKind,
    },
    PlayQueue(QueueSnapshot),
    NotInGroup,
    GroupDoesNotExist,
    LibraryAccessDenied,
}

/// A message for one session; `group_id` is `None` for the errors about
/// no group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub session_id: SessionId,
    pub group_id: Option<GroupId>,
    pub message: Message,
}
