//! `SocketFeeds`: the part of [`AppState`](crate::AppState) that keeps
//! WebSocket subscribers up to date: the lists clients follow and the
//! change messages waiting to be sent.

use std::sync::Arc;

use crate::events::activity_log_listener::ActivityLogListener;
use crate::events::library_change_notifier::LibraryChangeNotifier;
use crate::events::refresh_progress_notifier::RefreshProgressNotifier;
use crate::events::scheduled_tasks_listener::ScheduledTasksListener;
use crate::events::sessions_listener::SessionsListener;
use crate::events::user_data_notifier::UserDataNotifier;

/// What subscribed sockets are sent.
#[derive(Debug, Clone)]
pub struct SocketFeeds {
    /// The sockets following the session list (`SessionsStart`).
    pub sessions: Arc<SessionsListener>,
    /// The sockets subscribed to the activity log.
    pub activity_log: Arc<ActivityLogListener>,
    /// The sockets subscribed to task lists.
    pub scheduled_tasks: Arc<ScheduledTasksListener>,
    /// `UserDataChanged` messages waiting to be sent.
    pub user_data: Arc<UserDataNotifier>,
    /// `LibraryChanged` messages waiting to be sent.
    pub library_changes: Arc<LibraryChangeNotifier>,
    /// `RefreshProgress` messages waiting to be sent.
    pub refresh_progress: Arc<RefreshProgressNotifier>,
}

impl SocketFeeds {
    /// No subscribers; the scan's notifiers are shared with its hooks.
    #[must_use]
    pub fn new(
        library_changes: Arc<LibraryChangeNotifier>,
        refresh_progress: Arc<RefreshProgressNotifier>,
    ) -> Self {
        Self {
            sessions: Arc::new(SessionsListener::new()),
            activity_log: Arc::new(ActivityLogListener::new()),
            scheduled_tasks: Arc::new(ScheduledTasksListener::new()),
            user_data: Arc::new(UserDataNotifier::new()),
            library_changes,
            refresh_progress,
        }
    }
}
