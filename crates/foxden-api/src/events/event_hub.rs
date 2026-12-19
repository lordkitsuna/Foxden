//! `EventHub`: where server events are published (ADR 0061). Each event
//! is numbered and timestamped, kept in a ring of recent events so a
//! subscriber that lost its connection can resume, and broadcast to the
//! subscribers following live.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;

use chrono::Utc;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::events::server_event::EventRecord;
use crate::events::server_event::ServerEvent;

/// How many recent events are kept for resuming.
const RECENT_EVENTS: usize = 1024;
/// How many events a live subscriber may fall behind before it misses
/// some.
const LIVE_BACKLOG: usize = 1024;

/// The published events.
#[derive(Debug)]
pub struct EventHub {
    /// This run's id: numbers start again with another.
    instance: Uuid,
    sender: broadcast::Sender<Arc<EventRecord>>,
    state: Mutex<HubState>,
}

#[derive(Debug, Default)]
struct HubState {
    /// The next event's number; the first is 1.
    next: u64,
    recent: VecDeque<Arc<EventRecord>>,
}

/// A subscription: the kept events after the number asked for, then the
/// live ones.
#[derive(Debug)]
pub struct EventSubscription {
    /// Kept events after the number asked for, oldest first.
    pub backlog: Vec<Arc<EventRecord>>,
    /// Whether events after the number asked for are no longer kept.
    pub missed: bool,
    /// The last event published before the live ones (0 before the
    /// first).
    pub last: u64,
    /// The events published from now on.
    pub live: broadcast::Receiver<Arc<EventRecord>>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl EventHub {
    /// A hub with no events; the first is numbered 1.
    #[must_use]
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(LIVE_BACKLOG);
        Self {
            instance: Uuid::new_v4(),
            sender,
            state: Mutex::new(HubState {
                next: 1,
                recent: VecDeque::with_capacity(RECENT_EVENTS),
            }),
        }
    }

    /// Publishes `event`.
    ///
    /// # Panics
    /// The lock is poisoned (a panic while it was held).
    pub fn publish(&self, event: ServerEvent) {
        let mut state = self.state.lock().expect("the event hub lock");
        let record = Arc::new(EventRecord {
            sequence: state.next,
            date: Utc::now(),
            event,
        });
        state.next += 1;
        if state.recent.len() == RECENT_EVENTS {
            state.recent.pop_front();
        }
        state.recent.push_back(Arc::clone(&record));
        // No subscribers is not an error.
        let _ = self.sender.send(record);
    }

    /// Follows the events: those kept after `after` (none when `None`),
    /// then the live ones, without a gap or a repeat between them.
    ///
    /// # Panics
    /// The lock is poisoned (a panic while it was held).
    #[must_use]
    pub fn subscribe(&self, after: Option<u64>) -> EventSubscription {
        let state = self.state.lock().expect("the event hub lock");
        let live = self.sender.subscribe();
        let last = state.next - 1;
        let Some(after) = after else {
            return EventSubscription {
                backlog: Vec::new(),
                missed: false,
                last,
                live,
            };
        };
        let oldest = state
            .recent
            .front()
            .map_or(state.next, |record| record.sequence);
        let backlog = state
            .recent
            .iter()
            .filter(|record| record.sequence > after)
            .cloned()
            .collect();
        EventSubscription {
            backlog,
            // Past the last event: numbered before a restart.
            missed: after >= state.next || after.saturating_add(1) < oldest,
            last,
            live,
        }
    }

    /// This run's id (event numbers belong to it).
    #[must_use]
    pub fn instance(&self) -> Uuid {
        self.instance
    }

    /// The last published event's number (0 before the first).
    ///
    /// # Panics
    /// The lock is poisoned (a panic while it was held).
    #[must_use]
    pub fn last_sequence(&self) -> u64 {
        self.state.lock().expect("the event hub lock").next - 1
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::JfGuid;

    use super::*;
    use crate::events::server_event::UserEvent;

    fn user_created(name: &str) -> ServerEvent {
        ServerEvent::UserCreated(UserEvent {
            user_id: JfGuid::from(Uuid::from_u128(1)),
            user_name: name.to_owned(),
        })
    }

    #[test]
    fn events_are_numbered_and_resumed() {
        let hub = EventHub::new();
        hub.publish(user_created("a"));
        let mut following = hub.subscribe(None);
        hub.publish(user_created("b"));
        let live = following.live.try_recv().expect("a live event");
        assert_eq!(live.sequence, 2);
        let resumed = hub.subscribe(Some(1));
        let numbers: Vec<u64> = resumed
            .backlog
            .iter()
            .map(|record| record.sequence)
            .collect();
        assert_eq!(numbers, [2]);
        assert!(!resumed.missed);
        assert_eq!(hub.last_sequence(), 2);
    }

    #[test]
    fn a_resume_past_the_ring_is_marked() {
        let hub = EventHub::new();
        for _ in 0..=RECENT_EVENTS {
            hub.publish(user_created("a"));
        }
        let resumed = hub.subscribe(Some(0));
        assert!(resumed.missed, "event 1 is gone");
        assert_eq!(resumed.backlog.len(), RECENT_EVENTS);
        assert!(!hub.subscribe(Some(1)).missed, "event 2 is kept");
    }

    #[test]
    fn a_resume_from_before_a_restart_is_marked() {
        let hub = EventHub::new();
        hub.publish(user_created("a"));
        assert!(!hub.subscribe(Some(1)).missed, "up to date");
        let resumed = hub.subscribe(Some(5000));
        assert!(resumed.missed, "numbers start again after a restart");
        assert!(resumed.backlog.is_empty());
    }

    #[test]
    fn records_are_shaped_as_plugins_read_them() {
        let hub = EventHub::new();
        hub.publish(user_created("anna"));
        let record = &hub.subscribe(Some(0)).backlog[0];
        let json = serde_json::to_value(record.as_ref()).expect("serializes");
        assert_eq!(json["Sequence"], 1);
        assert_eq!(json["Type"], "UserCreated");
        assert_eq!(json["Data"]["UserId"], "00000000000000000000000000000001");
        assert_eq!(json["Data"]["UserName"], "anna");
        assert!(json["Date"].is_string());
    }
}
