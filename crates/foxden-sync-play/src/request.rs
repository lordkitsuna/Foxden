//! `Request`: what a member asks of its group (Jellyfin's
//! `IGroupPlaybackRequest`s).

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;

use crate::PlaylistItemId;
use crate::QueueMode;
use crate::QueuedItem;
use crate::RepeatMode;
use crate::ShuffleMode;
use crate::Ticks;

/// A member's player state in `Buffering` and `Ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerReport {
    /// When the report was made, on the server's clock as the client
    /// estimates it.
    pub when: DateTime<Utc>,
    pub position: Ticks,
    pub is_playing: bool,
    pub playlist_item_id: PlaylistItemId,
}

/// A request to the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `SetNewQueue`: a new playlist, playing `index` from `start`.
    Play {
        items: Vec<QueuedItem>,
        index: usize,
        start: Ticks,
    },
    SetPlaylistItem(PlaylistItemId),
    RemoveFromPlaylist {
        ids: Vec<PlaylistItemId>,
        clear_playlist: bool,
        clear_playing_item: bool,
    },
    MovePlaylistItem {
        id: PlaylistItemId,
        new_index: usize,
    },
    Queue {
        items: Vec<QueuedItem>,
        mode: QueueMode,
    },
    Unpause,
    Pause,
    Stop,
    Seek(Ticks),
    Buffer(PlayerReport),
    Ready(PlayerReport),
    /// The entry the member is playing, so that only the first of several
    /// members reaching the end moves the group on.
    NextItem(PlaylistItemId),
    PreviousItem(PlaylistItemId),
    SetRepeatMode(RepeatMode),
    SetShuffleMode(ShuffleMode),
    /// The member's round trip to the server.
    Ping(TimeDelta),
    /// True: the member stops following the group (its player failed or
    /// stopped); false: it follows again.
    IgnoreWait(bool),
}

/// `PlaybackRequestType`: a request's kind, the reason of a state update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Play,
    SetPlaylistItem,
    RemoveFromPlaylist,
    MovePlaylistItem,
    Queue,
    Unpause,
    Pause,
    Stop,
    Seek,
    Buffer,
    Ready,
    NextItem,
    PreviousItem,
    SetRepeatMode,
    SetShuffleMode,
    Ping,
    IgnoreWait,
}

impl Request {
    #[must_use]
    pub const fn kind(&self) -> RequestKind {
        match self {
            Self::Play { .. } => RequestKind::Play,
            Self::SetPlaylistItem(_) => RequestKind::SetPlaylistItem,
            Self::RemoveFromPlaylist { .. } => RequestKind::RemoveFromPlaylist,
            Self::MovePlaylistItem { .. } => RequestKind::MovePlaylistItem,
            Self::Queue { .. } => RequestKind::Queue,
            Self::Unpause => RequestKind::Unpause,
            Self::Pause => RequestKind::Pause,
            Self::Stop => RequestKind::Stop,
            Self::Seek(_) => RequestKind::Seek,
            Self::Buffer(_) => RequestKind::Buffer,
            Self::Ready(_) => RequestKind::Ready,
            Self::NextItem(_) => RequestKind::NextItem,
            Self::PreviousItem(_) => RequestKind::PreviousItem,
            Self::SetRepeatMode(_) => RequestKind::SetRepeatMode,
            Self::SetShuffleMode(_) => RequestKind::SetShuffleMode,
            Self::Ping(_) => RequestKind::Ping,
            Self::IgnoreWait(_) => RequestKind::IgnoreWait,
        }
    }
}
