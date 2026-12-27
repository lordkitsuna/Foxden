//! `SyncPlayHub`: the SyncPlay groups (`foxden_sync_play`) behind a lock,
//! the delivery of what they send, and their timer.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use foxden_sync_play::Delivery;
use foxden_sync_play::SyncPlayGroups;
use foxden_sync_play::SyncPlaySettings;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::sync_play::sync_play_message;

/// How often the groups' timers run while groups exist.
const TICK: Duration = Duration::from_millis(250);

/// The groups of the server.
#[derive(Debug, Default)]
pub struct SyncPlayHub {
    groups: Mutex<SyncPlayGroups>,
    /// Wakes the timer when a group is made.
    group_made: Notify,
}

impl SyncPlayHub {
    #[must_use]
    pub fn new(settings: SyncPlaySettings) -> Self {
        Self {
            groups: Mutex::new(SyncPlayGroups::new(settings)),
            group_made: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SyncPlayGroups> {
        self.groups.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the groups.
    pub fn read<T>(&self, read: impl FnOnce(&SyncPlayGroups) -> T) -> T {
        read(&self.lock())
    }

    /// Changes the groups at `now` and sends what they say, before the
    /// next change: two changes at once (a request and the timer, two
    /// members) reach every socket in the order they were made, so no
    /// member gets an older `Pause` after a newer `Unpause`.
    pub fn change<T>(
        &self,
        state: &AppState,
        now: DateTime<Utc>,
        change: impl FnOnce(&mut SyncPlayGroups, DateTime<Utc>, &mut Vec<Delivery>) -> T,
    ) -> T {
        let mut out = Vec::new();
        let (answer, any_group) = {
            let mut groups = self.lock();
            let answer = change(&mut groups, now, &mut out);
            // Only queued here (`SessionSockets` takes no other lock).
            deliver(state, &out);
            (answer, !groups.is_empty())
        };
        if any_group {
            self.group_made.notify_one();
        }
        answer
    }
}

/// Sends each delivery to every open socket of its session.
pub fn deliver(state: &AppState, deliveries: &[Delivery]) {
    for delivery in deliveries {
        let text = sync_play_message::to_text(delivery);
        state
            .session_sockets
            .send_all(delivery.session_id.as_str(), &text);
    }
}

/// Runs the groups' timers until `shutdown`, resting while there are no
/// groups.
pub async fn run_sync_play(state: AppState, shutdown: CancellationToken) {
    let mut ticks = tokio::time::interval(TICK);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let idle = state.sync_play.read(SyncPlayGroups::is_empty);
        if idle {
            tokio::select! {
                () = state.sync_play.group_made.notified() => {}
                () = shutdown.cancelled() => return,
            }
        }
        tokio::select! {
            _ = ticks.tick() => {}
            () = shutdown.cancelled() => return,
        }
        state
            .sync_play
            .change(&state, Utc::now(), |groups, now, out| groups.tick(now, out));
    }
}
