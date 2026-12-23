//! `PeriodicSubscribers`: the subscription part of Jellyfin's
//! `BasePeriodicWebSocketListener`. A socket subscribes with
//! `<Name>Start` (data `"<initial delay ms>,<interval ms>"`; anything else
//! is dropped) and leaves with `<Name>Stop` or by closing. Nothing is
//! sent at once: an event sends to every subscriber when forced, else
//! only to those whose interval has passed since their last message.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use crate::sessions::session_sockets::SessionSockets;
use crate::sessions::session_sockets::SocketKey;

#[derive(Debug)]
struct Subscriber<V> {
    socket: SocketKey,
    /// What the subscriber may see.
    viewer: V,
    interval: Duration,
    /// `DateLastSendUtc`; none before the first message.
    last_sent: Option<Instant>,
}

/// Whether an event sends to every subscriber (`SendData(true)`) or only
/// to those due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Forced,
    WhenDue,
}

/// The subscribed sockets of one listener.
#[derive(Debug)]
pub struct PeriodicSubscribers<V> {
    subscribers: Mutex<Vec<Subscriber<V>>>,
}

impl<V> Default for PeriodicSubscribers<V> {
    fn default() -> Self {
        Self {
            subscribers: Mutex::new(Vec::new()),
        }
    }
}

impl<V: Copy> PeriodicSubscribers<V> {
    fn lock(&self) -> MutexGuard<'_, Vec<Subscriber<V>>> {
        self.subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `<Name>Start`; false when `data` is not two numbers (Jellyfin's
    /// `long.Parse` throws and the message is dropped). A socket that
    /// subscribed already gets the new interval (Jellyfin adds it again,
    /// so a client repeating the message multiplies every list it gets).
    pub fn start(&self, socket: SocketKey, viewer: V, data: Option<&str>) -> bool {
        let Some(interval) = data.and_then(parse_interval) else {
            return false;
        };
        let mut subscribers = self.lock();
        subscribers.retain(|subscriber| subscriber.socket != socket);
        subscribers.push(Subscriber {
            socket,
            viewer,
            interval,
            last_sent: None,
        });
        true
    }

    /// `<Name>Stop`, or the socket closed.
    pub fn stop(&self, socket: &SocketKey) {
        self.lock()
            .retain(|subscriber| subscriber.socket != *socket);
    }

    /// Whether no socket subscribed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Sends what `message` gives for each subscriber's viewer (none:
    /// nothing) to the subscribers `delivery` reaches.
    pub fn send(
        &self,
        sockets: &SessionSockets,
        delivery: Delivery,
        mut message: impl FnMut(V) -> Option<String>,
    ) {
        let now = Instant::now();
        let mut subscribers = self.lock();
        for subscriber in subscribers.iter_mut() {
            let due = subscriber
                .last_sent
                .is_none_or(|sent| now.duration_since(sent) >= subscriber.interval);
            if delivery == Delivery::WhenDue && !due {
                continue;
            }
            let Some(text) = message(subscriber.viewer) else {
                continue;
            };
            if sockets.send_to(&subscriber.socket, text) {
                subscriber.last_sent = Some(now);
            }
        }
    }
}

/// `"<due ms>,<period ms>"`: the period.
fn parse_interval(data: &str) -> Option<Duration> {
    let mut values = data.split(',');
    let _due: i64 = values.next()?.trim().parse().ok()?;
    let period: i64 = values.next()?.trim().parse().ok()?;
    Some(Duration::from_millis(u64::try_from(period).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_socket_subscribes_once() {
        let subscribers = PeriodicSubscribers::default();
        let socket = SocketKey {
            session_id: "s".to_owned(),
            id: 1,
        };
        for _ in 0..3 {
            assert!(subscribers.start(socket.clone(), (), Some("0,1500")));
        }
        assert_eq!(subscribers.lock().len(), 1);
        subscribers.stop(&socket);
        assert!(subscribers.is_empty());
    }

    #[test]
    fn start_data_is_two_numbers() {
        assert_eq!(parse_interval("0,1500"), Some(Duration::from_millis(1500)));
        assert_eq!(
            parse_interval(" 10 , 2000 "),
            Some(Duration::from_millis(2000))
        );
        assert_eq!(parse_interval("0,-5"), Some(Duration::ZERO));
        assert_eq!(parse_interval("1500"), None);
        assert_eq!(parse_interval("a,b"), None);
    }
}
