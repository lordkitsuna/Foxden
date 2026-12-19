//! `sync_play_message`: SyncPlay's messages on the wire (the
//! `SyncPlayCommand` and `SyncPlayGroupUpdate` WebSocket messages, and
//! `GroupInfoDto`).

use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::GroupRepeatMode;
use foxden_model::generated::enums::GroupShuffleMode;
use foxden_model::generated::enums::GroupStateType;
use foxden_model::generated::enums::GroupUpdateType;
use foxden_model::generated::enums::PlayQueueUpdateReason;
use foxden_model::generated::enums::PlaybackRequestType;
use foxden_model::generated::enums::SendCommandType;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::GroupInfoDto;
use foxden_model::generated::objects::GroupStateUpdate;
use foxden_model::generated::objects::GroupUpdate;
use foxden_model::generated::objects::PlayQueueUpdate;
use foxden_model::generated::objects::SendCommand;
use foxden_model::generated::objects::SyncPlayCommandMessage;
use foxden_model::generated::objects::SyncPlayGroupDoesNotExistUpdate;
use foxden_model::generated::objects::SyncPlayGroupJoinedUpdate;
use foxden_model::generated::objects::SyncPlayGroupLeftUpdate;
use foxden_model::generated::objects::SyncPlayGroupUpdateMessage;
use foxden_model::generated::objects::SyncPlayLibraryAccessDeniedUpdate;
use foxden_model::generated::objects::SyncPlayNotInGroupUpdate;
use foxden_model::generated::objects::SyncPlayPlayQueueUpdate;
use foxden_model::generated::objects::SyncPlayQueueItem;
use foxden_model::generated::objects::SyncPlayStateUpdate;
use foxden_model::generated::objects::SyncPlayUserJoinedUpdate;
use foxden_model::generated::objects::SyncPlayUserLeftUpdate;
use foxden_sync_play::Command;
use foxden_sync_play::CommandKind;
use foxden_sync_play::Delivery;
use foxden_sync_play::GroupInfo;
use foxden_sync_play::GroupState;
use foxden_sync_play::Message;
use foxden_sync_play::QueueSnapshot;
use foxden_sync_play::QueueUpdateReason;
use foxden_sync_play::RepeatMode;
use foxden_sync_play::RequestKind;
use foxden_sync_play::ShuffleMode;
use uuid::Uuid;

use crate::sessions::web_socket_connection;

/// The WebSocket text of a delivery.
#[must_use]
pub fn to_text(delivery: &Delivery) -> String {
    let group_id = delivery.group_id.map_or(Uuid::nil(), |id| id.as_uuid());
    let text = match &delivery.message {
        Message::Command(command) => serde_json::to_string(&SyncPlayCommandMessage {
            data: Some(command_dto(group_id, command)),
            message_id: web_socket_connection::new_message_id(),
            message_type: SessionMessageType::SyncPlayCommand,
        }),
        message => serde_json::to_string(&SyncPlayGroupUpdateMessage {
            data: update(JfGuid::from_uuid(group_id), message),
            message_id: web_socket_connection::new_message_id(),
            message_type: SessionMessageType::SyncPlayGroupUpdate,
        }),
    };
    text.expect("SyncPlay messages serialize")
}

fn command_dto(group_id: Uuid, command: &Command) -> SendCommand {
    SendCommand {
        command: match command.kind {
            CommandKind::Unpause => SendCommandType::Unpause,
            CommandKind::Pause => SendCommandType::Pause,
            CommandKind::Stop => SendCommandType::Stop,
            CommandKind::Seek => SendCommandType::Seek,
        },
        emitted_at: JfDateTime::from_datetime(command.emitted_at),
        group_id: JfGuid::from_uuid(group_id),
        playlist_item_id: JfGuid::from_uuid(
            command
                .playlist_item_id
                .map_or(Uuid::nil(), |id| id.as_uuid()),
        ),
        position_ticks: Some(command.position.get()),
        when: JfDateTime::from_datetime(command.when),
    }
}

/// A `GroupUpdate`; Jellyfin's errors carry an empty text.
fn update(group_id: JfGuid, message: &Message) -> GroupUpdate {
    match message {
        Message::GroupJoined(info) => GroupUpdate::GroupJoined(SyncPlayGroupJoinedUpdate {
            data: info_dto(info),
            group_id,
            r#type: GroupUpdateType::GroupJoined,
        }),
        Message::UserJoined(name) => GroupUpdate::UserJoined(SyncPlayUserJoinedUpdate {
            data: name.clone(),
            group_id,
            r#type: GroupUpdateType::UserJoined,
        }),
        Message::UserLeft(name) => GroupUpdate::UserLeft(SyncPlayUserLeftUpdate {
            data: name.clone(),
            group_id,
            r#type: GroupUpdateType::UserLeft,
        }),
        Message::GroupLeft => GroupUpdate::GroupLeft(SyncPlayGroupLeftUpdate {
            data: group_id.into_uuid().hyphenated().to_string(),
            group_id,
            r#type: GroupUpdateType::GroupLeft,
        }),
        Message::StateUpdate { state, reason } => GroupUpdate::StateUpdate(SyncPlayStateUpdate {
            data: GroupStateUpdate {
                reason: request_type(*reason),
                state: state_type(*state),
            },
            group_id,
            r#type: GroupUpdateType::StateUpdate,
        }),
        Message::PlayQueue(snapshot) => GroupUpdate::PlayQueue(SyncPlayPlayQueueUpdate {
            data: queue_dto(snapshot),
            group_id,
            r#type: GroupUpdateType::PlayQueue,
        }),
        Message::NotInGroup => GroupUpdate::NotInGroup(SyncPlayNotInGroupUpdate {
            data: String::new(),
            group_id,
            r#type: GroupUpdateType::NotInGroup,
        }),
        Message::GroupDoesNotExist => {
            GroupUpdate::GroupDoesNotExist(SyncPlayGroupDoesNotExistUpdate {
                data: String::new(),
                group_id,
                r#type: GroupUpdateType::GroupDoesNotExist,
            })
        }
        Message::LibraryAccessDenied => {
            GroupUpdate::LibraryAccessDenied(SyncPlayLibraryAccessDeniedUpdate {
                data: String::new(),
                group_id,
                r#type: GroupUpdateType::LibraryAccessDenied,
            })
        }
        Message::Command(_) => unreachable!("commands are sent as SyncPlayCommand"),
    }
}

/// `GroupInfoDto`.
#[must_use]
pub fn info_dto(info: &GroupInfo) -> GroupInfoDto {
    GroupInfoDto {
        group_id: JfGuid::from_uuid(info.id.as_uuid()),
        group_name: info.name.clone(),
        last_updated_at: JfDateTime::from_datetime(info.last_updated_at),
        participants: info.participants.clone(),
        state: state_type(info.state),
    }
}

fn queue_dto(snapshot: &QueueSnapshot) -> PlayQueueUpdate {
    let mut playlist = Vec::with_capacity(snapshot.entries.len());
    for entry in &snapshot.entries {
        playlist.push(SyncPlayQueueItem {
            item_id: JfGuid::from_uuid(entry.item_id.as_uuid()),
            playlist_item_id: JfGuid::from_uuid(entry.playlist_item_id.as_uuid()),
        });
    }
    PlayQueueUpdate {
        is_playing: snapshot.is_playing,
        last_update: JfDateTime::from_datetime(snapshot.last_update),
        playing_item_index: snapshot
            .playing_index
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1),
        playlist,
        reason: match snapshot.reason {
            QueueUpdateReason::NewPlaylist => PlayQueueUpdateReason::NewPlaylist,
            QueueUpdateReason::SetCurrentItem => PlayQueueUpdateReason::SetCurrentItem,
            QueueUpdateReason::RemoveItems => PlayQueueUpdateReason::RemoveItems,
            QueueUpdateReason::MoveItem => PlayQueueUpdateReason::MoveItem,
            QueueUpdateReason::Queue => PlayQueueUpdateReason::Queue,
            QueueUpdateReason::QueueNext => PlayQueueUpdateReason::QueueNext,
            QueueUpdateReason::NextItem => PlayQueueUpdateReason::NextItem,
            QueueUpdateReason::PreviousItem => PlayQueueUpdateReason::PreviousItem,
            QueueUpdateReason::RepeatMode => PlayQueueUpdateReason::RepeatMode,
            QueueUpdateReason::ShuffleMode => PlayQueueUpdateReason::ShuffleMode,
        },
        repeat_mode: match snapshot.repeat_mode {
            RepeatMode::One => GroupRepeatMode::RepeatOne,
            RepeatMode::All => GroupRepeatMode::RepeatAll,
            RepeatMode::None => GroupRepeatMode::RepeatNone,
        },
        shuffle_mode: match snapshot.shuffle_mode {
            ShuffleMode::Sorted => GroupShuffleMode::Sorted,
            ShuffleMode::Shuffle => GroupShuffleMode::Shuffle,
        },
        start_position_ticks: snapshot.start_position.get(),
    }
}

const fn state_type(state: GroupState) -> GroupStateType {
    match state {
        GroupState::Idle => GroupStateType::Idle,
        GroupState::Waiting => GroupStateType::Waiting,
        GroupState::Paused => GroupStateType::Paused,
        GroupState::Playing => GroupStateType::Playing,
    }
}

const fn request_type(kind: RequestKind) -> PlaybackRequestType {
    match kind {
        RequestKind::Play => PlaybackRequestType::Play,
        RequestKind::SetPlaylistItem => PlaybackRequestType::SetPlaylistItem,
        RequestKind::RemoveFromPlaylist => PlaybackRequestType::RemoveFromPlaylist,
        RequestKind::MovePlaylistItem => PlaybackRequestType::MovePlaylistItem,
        RequestKind::Queue => PlaybackRequestType::Queue,
        RequestKind::Unpause => PlaybackRequestType::Unpause,
        RequestKind::Pause => PlaybackRequestType::Pause,
        RequestKind::Stop => PlaybackRequestType::Stop,
        RequestKind::Seek => PlaybackRequestType::Seek,
        RequestKind::Buffer => PlaybackRequestType::Buffer,
        RequestKind::Ready => PlaybackRequestType::Ready,
        RequestKind::NextItem => PlaybackRequestType::NextItem,
        RequestKind::PreviousItem => PlaybackRequestType::PreviousItem,
        RequestKind::SetRepeatMode => PlaybackRequestType::SetRepeatMode,
        RequestKind::SetShuffleMode => PlaybackRequestType::SetShuffleMode,
        RequestKind::Ping => PlaybackRequestType::Ping,
        RequestKind::IgnoreWait => PlaybackRequestType::IgnoreWait,
    }
}
