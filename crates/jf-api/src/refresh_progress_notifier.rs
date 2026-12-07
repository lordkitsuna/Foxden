//! `RefreshProgressNotifier`: the refresh part of Jellyfin's
//! `LibraryChangedNotifier`, with `ProviderManager`'s tracking of active
//! refreshes. Only libraries report progress (`EnableRefreshMessage`:
//! top-level folders). A scan's start (0), each rise of its share and its
//! end (100) send administrators' sessions `RefreshProgress`
//! `{"ItemId":"<N>","Progress":"<percent>"}`, then the same for the
//! library holding it (itself) with its share as now tracked, 0 once it
//! ended. Shares between 0 and 100 are sent at most once a second per
//! library.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use jf_core::ItemId;
use jf_core::PermissionKind;
use jf_library::scan::ScanProgress;
use jf_model::generated::enums::SessionMessageType;
use jf_model::generated::objects::RefreshProgressMessage;
use tokio::sync::mpsc;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::ApiError;
use crate::AppState;
use crate::web_socket_connection;

/// The shortest gap between two messages for a library mid-scan.
const MESSAGE_GAP: Duration = Duration::from_secs(1);

/// The scan steps waiting to be announced.
#[derive(Debug)]
pub struct RefreshProgressNotifier {
    steps: UnboundedSender<ScanProgress>,
    /// Taken by the task sending the messages.
    queued: Mutex<Option<UnboundedReceiver<ScanProgress>>>,
}

impl Default for RefreshProgressNotifier {
    fn default() -> Self {
        let (steps, queued) = mpsc::unbounded_channel();
        Self {
            steps,
            queued: Mutex::new(Some(queued)),
        }
    }
}

impl RefreshProgressNotifier {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A scan step, to be announced in order.
    pub fn tell(&self, step: ScanProgress) {
        let _ = self.steps.send(step);
    }

    /// Announces the steps until `shutdown` (once per notifier).
    pub async fn run(state: AppState, shutdown: CancellationToken) {
        let queued = state
            .refresh_progress_notifier
            .queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut queued) = queued else {
            tracing::warn!("the refresh progress notifier runs already");
            return;
        };
        let mut tracker = RefreshTracker::default();
        loop {
            let step = tokio::select! {
                Some(step) = queued.recv() => step,
                () = shutdown.cancelled() => return,
            };
            for message in tracker.messages(step, Instant::now()) {
                if let Err(error) = send_to_admins(&state, message).await {
                    tracing::warn!(?error, "cannot send RefreshProgress");
                }
            }
        }
    }
}

/// One `RefreshProgress` message.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Announcement {
    item: ItemId,
    percent: f64,
}

/// The libraries being scanned and when each was last announced.
#[derive(Debug, Default)]
struct RefreshTracker {
    /// `_activeRefreshes`.
    active: HashMap<ItemId, f64>,
    /// `_lastProgressMessageTimes`.
    last_sent: HashMap<ItemId, Instant>,
}

impl RefreshTracker {
    /// The messages `step` sends at `now`.
    fn messages(&mut self, step: ScanProgress, now: Instant) -> Vec<Announcement> {
        match step {
            ScanProgress::Started { library } => {
                self.active.insert(library, 0.0);
                self.announce(library, 0.0, now)
            }
            ScanProgress::Advanced { library, percent } => {
                match self.active.get_mut(&library) {
                    // Not refreshing, or out of order.
                    None => return Vec::new(),
                    Some(current) if percent <= *current => return Vec::new(),
                    Some(current) => *current = percent,
                }
                self.announce(library, percent, now)
            }
            ScanProgress::Completed { library } => {
                self.active.remove(&library);
                let messages = self.announce(library, 100.0, now);
                self.last_sent.remove(&library);
                messages
            }
        }
    }

    /// `OnProviderRefreshProgress` for a library: its own message, then
    /// its collection folder's (itself) at the tracked share.
    fn announce(&mut self, library: ItemId, percent: f64, now: Instant) -> Vec<Announcement> {
        let mid_scan = percent > 0.0 && percent < 100.0;
        if let Some(last) = self.last_sent.get(&library)
            && mid_scan
            && now.duration_since(*last) < MESSAGE_GAP
        {
            return Vec::new();
        }
        self.last_sent.insert(library, now);
        let tracked = self.active.get(&library).copied().unwrap_or(0.0);
        vec![
            Announcement {
                item: library,
                percent,
            },
            Announcement {
                item: library,
                percent: tracked,
            },
        ]
    }
}

/// `SendMessageToAdminSessions`: every session an administrator is in.
async fn send_to_admins(state: &AppState, message: Announcement) -> Result<(), ApiError> {
    let users = state.sessions.user_ids();
    if users.is_empty() {
        return Ok(());
    }
    let mut session_ids: Vec<String> = Vec::new();
    for user in state.database.users().details(&users).await? {
        if user.has_permission(PermissionKind::IsAdministrator) {
            for id in state.sessions.session_ids_of_user(user.id) {
                if !session_ids.contains(&id) {
                    session_ids.push(id);
                }
            }
        }
    }
    let mut data = BTreeMap::new();
    data.insert(
        "ItemId".to_owned(),
        Some(message.item.as_uuid().simple().to_string()),
    );
    data.insert("Progress".to_owned(), Some(message.percent.to_string()));
    let message = RefreshProgressMessage {
        data: Some(data),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::RefreshProgress,
    };
    let text =
        serde_json::to_string(&message).map_err(|error| ApiError::Internal(error.to_string()))?;
    for session_id in session_ids {
        state.session_sockets.send(&session_id, text.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use jf_core::ItemId;
    use jf_library::scan::ScanProgress;

    use super::RefreshTracker;

    fn percents(tracker: &mut RefreshTracker, step: ScanProgress, now: Instant) -> Vec<f64> {
        let messages = tracker.messages(step, now);
        messages.iter().map(|message| message.percent).collect()
    }

    #[test]
    fn progress_rises_at_most_once_a_second_and_ends_at_zero() {
        let library = ItemId::from_uuid(uuid::Uuid::from_u128(7));
        let mut tracker = RefreshTracker::default();
        let start = Instant::now();
        let at = |tenths: u64| start + Duration::from_millis(tenths * 100);
        let advanced = |percent: f64| ScanProgress::Advanced { library, percent };
        assert_eq!(
            percents(&mut tracker, ScanProgress::Started { library }, at(0)),
            [0.0, 0.0],
            "the start, then the library as tracked"
        );
        assert_eq!(
            percents(&mut tracker, advanced(10.0), at(1)),
            [] as [f64; 0],
            "too soon"
        );
        assert_eq!(
            percents(&mut tracker, advanced(20.0), at(11)),
            [20.0, 20.0],
            "a second later"
        );
        assert_eq!(
            percents(&mut tracker, advanced(15.0), at(30)),
            [] as [f64; 0],
            "no step back"
        );
        assert_eq!(
            percents(&mut tracker, advanced(100.0), at(31)),
            [100.0, 100.0],
            "the end is never held back"
        );
        assert_eq!(
            percents(&mut tracker, ScanProgress::Completed { library }, at(32)),
            [100.0, 0.0],
            "done, and no longer tracked"
        );
        assert_eq!(
            percents(&mut tracker, advanced(50.0), at(50)),
            [] as [f64; 0],
            "not refreshing"
        );
    }
}
