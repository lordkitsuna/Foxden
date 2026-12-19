//! `ScheduledTasksListener`: Jellyfin's `ScheduledTasksWebSocketListener`.
//! A socket subscribes with `ScheduledTasksInfoStart` (an administrator's
//! or an API key's; Jellyfin lets any user in) and gets
//! `ScheduledTasksInfo` (the visible tasks' `TaskInfo`, by name, the empty
//! `MessageId`) when a task starts or ends, and on its progress when due.

use foxden_model::JfGuid;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::ScheduledTasksInfoMessage;
use foxden_model::generated::objects::TaskInfo;

use crate::AppState;
use crate::sessions::periodic_subscribers::Delivery;
use crate::sessions::periodic_subscribers::PeriodicSubscribers;
use crate::sessions::session_sockets::SocketKey;

/// The sockets subscribed to task lists.
#[derive(Debug, Default)]
pub struct ScheduledTasksListener {
    subscribers: PeriodicSubscribers<()>,
}

impl ScheduledTasksListener {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `ScheduledTasksInfoStart`; false when `data` is not two numbers.
    pub fn start(&self, socket: SocketKey, data: Option<&str>) -> bool {
        self.subscribers.start(socket, (), data)
    }

    /// `ScheduledTasksInfoStop`, or the socket closed.
    pub fn stop(&self, socket: &SocketKey) {
        self.subscribers.stop(socket);
    }

    /// A task started, progressed or ended.
    pub fn notify(&self, state: &AppState, delivery: Delivery) {
        if self.subscribers.is_empty() {
            return;
        }
        let Some(text) = tasks_text(state) else {
            return;
        };
        self.subscribers
            .send(&state.session_sockets, delivery, |()| Some(text.clone()));
    }
}

/// `GetDataToSend`: the tasks that are not hidden, by name.
fn tasks_text(state: &AppState) -> Option<String> {
    let config = state.config.server();
    let mut tasks: Vec<TaskInfo> = state
        .tasks
        .workers()
        .iter()
        .map(|worker| worker.info(&config))
        .filter(|task| !task.is_hidden)
        .collect();
    tasks.sort_by(|left, right| left.name.cmp(&right.name));
    let message = ScheduledTasksInfoMessage {
        data: Some(tasks),
        message_id: JfGuid::default(),
        message_type: SessionMessageType::ScheduledTasksInfo,
    };
    serde_json::to_string(&message).ok()
}
