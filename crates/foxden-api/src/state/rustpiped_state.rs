//! `RustpipedState`: the part of [`AppState`](crate::AppState) for
//! rustpiped links (P20.9, ADR 0010).

use std::sync::Arc;

use crate::rustpiped::remote_detail::RemoteDetails;
use crate::rustpiped::remote_playback::RemotePlaylists;
use crate::rustpiped::remote_relay::RemoteRelay;
use crate::rustpiped::rustpiped_history::HistoryPushes;
use crate::rustpiped::rustpiped_sync::LinkSyncs;
use crate::rustpiped::rustpiped_sync::LiveSeen;

/// rustpiped clients' shared parts and what they read lately.
#[derive(Debug, Clone)]
pub struct RustpipedState {
    /// The HTTP client every user's rustpiped link shares.
    pub http: reqwest::Client,
    /// Held by the rustpiped sync: one at a time (the task and a fresh
    /// link may overlap).
    pub sync_turn: Arc<tokio::sync::Mutex<()>>,
    /// The users whose sync after linking is queued or running.
    pub link_syncs: Arc<LinkSyncs>,
    /// Master playlists read lately (P20.9d).
    pub playlists: Arc<RemotePlaylists>,
    /// Video details read lately (P20.9e).
    pub details: Arc<RemoteDetails>,
    /// The relays ffmpeg reads DASH streams through, adding the key.
    pub relay: Arc<RemoteRelay>,
    /// Each user's live broadcasts at their last sync (P20.9f).
    pub live_seen: Arc<LiveSeen>,
    /// When each user's videos were last pushed (P20.9g).
    pub history_pushes: Arc<HistoryPushes>,
}

impl RustpipedState {
    /// Nothing read yet, sharing `http`.
    #[must_use]
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            sync_turn: Arc::new(tokio::sync::Mutex::new(())),
            link_syncs: Arc::new(LinkSyncs::default()),
            playlists: Arc::new(RemotePlaylists::default()),
            details: Arc::new(RemoteDetails::default()),
            relay: Arc::new(RemoteRelay::default()),
            live_seen: Arc::new(LiveSeen::default()),
            history_pushes: Arc::new(HistoryPushes::default()),
        }
    }

    /// Forgets the playlists, details and relays read with `owner`'s key
    /// (everyone's for `None`): unlinked, or the instance changed.
    pub fn forget_reads(&self, owner: Option<uuid::Uuid>) {
        self.playlists.forget(owner);
        self.details.forget(owner);
        self.relay.forget(owner);
    }
}
