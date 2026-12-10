//! `TrickplayQueue`: videos whose trickplay sets are brought up to date
//! outside the scheduled task, as Jellyfin's `TrickplayProvider` does
//! during scans and refreshes (only in libraries with
//! `ExtractTrickplayImagesDuringLibraryScan`). Scans and refreshes queue
//! the videos they touched and go on (Jellyfin's `NonBlocking`; the
//! `Blocking` behaviour is not followed: a scan never waits); one worker
//! makes them, one video at a time with the task (the queue's lock).

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::PoisonError;

use jf_core::ItemId;
use tokio::sync::MutexGuard;
use tokio::sync::mpsc;

use crate::AppState;
use crate::trickplay_refresh;
use crate::trickplay_refresh::RefreshMode;

/// A queued request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct QueuedRefresh {
    /// The video, or a folder whose videos are meant.
    root: ItemId,
    mode: RefreshMode,
}

/// The queue and the lock that makes one video at a time.
#[derive(Debug)]
pub struct TrickplayQueue {
    lock: tokio::sync::Mutex<()>,
    /// The requests queued and not yet started (a request already
    /// waiting is not queued twice).
    pending: Mutex<HashSet<QueuedRefresh>>,
    sender: mpsc::UnboundedSender<QueuedRefresh>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<QueuedRefresh>>>,
}

impl Default for TrickplayQueue {
    fn default() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            lock: tokio::sync::Mutex::new(()),
            pending: Mutex::new(HashSet::new()),
            sender,
            receiver: Mutex::new(Some(receiver)),
        }
    }
}

impl TrickplayQueue {
    /// An empty queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues the videos at or below `root`, refreshed as `mode` says.
    pub fn queue(&self, root: ItemId, mode: RefreshMode) {
        let request = QueuedRefresh { root, mode };
        let added = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request);
        if added {
            // Without a worker (tests, shutdown) the request is dropped.
            let _ = self.sender.send(request);
        }
    }

    /// Waits for the turn to make a video's sets.
    pub async fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().await
    }
}

/// Works through the queue until the server stops (once: a second call
/// returns at once). Run it as its own task: a video takes a while.
pub async fn run_trickplay_queue(state: &AppState) {
    let receiver = state
        .trickplay
        .receiver
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(mut receiver) = receiver else {
        return;
    };
    while let Some(request) = receiver.recv().await {
        state
            .trickplay
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&request);
        if let Err(error) = refresh_root(state, request).await {
            tracing::error!(root = %request.root.as_uuid(), %error, "Error creating trickplay files");
        }
    }
}

/// Brings the videos of one request up to date.
async fn refresh_root(
    state: &AppState,
    request: QueuedRefresh,
) -> Result<(), trickplay_refresh::TrickplayRefreshError> {
    let videos = state
        .database
        .trickplay()
        .videos_under(request.root)
        .await?;
    for video in videos {
        let Some(library_id) = video.library_id else {
            continue;
        };
        let during_scans = state
            .database
            .libraries()
            .get(library_id)
            .await?
            .is_some_and(|library| library.options.extract_trickplay_images_during_library_scan);
        if !during_scans {
            continue;
        }
        if let Err(error) = trickplay_refresh::refresh(state, &video, request.mode).await {
            tracing::error!(path = %video.path, %error, "Error creating trickplay files");
        }
    }
    Ok(())
}
