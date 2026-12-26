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

impl<V> Subscriber<V> {
    /// Whether its interval has passed since its last message at `now`.
    fn is_due(&self, now: Instant) -> bool {
        self.last_sent
            .is_none_or(|sent| now.duration_since(sent) >= self.interval)
    }
}

/// A subscriber an event reaches.
struct Reached<V> {
    socket: SocketKey,
    viewer: V,
}

/// The message made for one viewer (none: nothing to send).
struct ViewerText<V> {
    viewer: V,
    text: Option<String>,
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

impl<V: Copy + PartialEq> PeriodicSubscribers<V> {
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

    /// Whether `delivery` now reaches any subscriber: a message that
    /// costs much to make is made only then.
    #[must_use]
    pub fn reaches_any(&self, delivery: Delivery) -> bool {
        let now = Instant::now();
        let subscribers = self.lock();
        match delivery {
            Delivery::Forced => !subscribers.is_empty(),
            Delivery::WhenDue => subscribers.iter().any(|subscriber| subscriber.is_due(now)),
        }
    }

    /// Sends what `message` gives for each subscriber's viewer (none:
    /// nothing) to the subscribers `delivery` reaches. `message` runs once
    /// per distinct viewer, outside the subscribers' lock.
    pub fn send(
        &self,
        sockets: &SessionSockets,
        delivery: Delivery,
        mut message: impl FnMut(V) -> Option<String>,
    ) {
        let now = Instant::now();
        let mut reached: Vec<Reached<V>> = Vec::new();
        for subscriber in self.lock().iter() {
            if delivery == Delivery::WhenDue && !subscriber.is_due(now) {
                continue;
            }
            reached.push(Reached {
                socket: subscriber.socket.clone(),
                viewer: subscriber.viewer,
            });
        }
        let mut texts: Vec<ViewerText<V>> = Vec::new();
        let mut sent: Vec<SocketKey> = Vec::new();
        for target in reached {
            let index = match texts.iter().position(|made| made.viewer == target.viewer) {
                Some(index) => index,
                None => {
                    texts.push(ViewerText {
                        viewer: target.viewer,
                        text: message(target.viewer),
                    });
                    texts.len() - 1
                }
            };
            let Some(text) = &texts[index].text else {
                continue;
            };
            if sockets.send_to(&target.socket, text.clone()) {
                sent.push(target.socket);
            }
        }
        if sent.is_empty() {
            return;
        }
        for subscriber in self.lock().iter_mut() {
            if sent.contains(&subscriber.socket) {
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
    fn only_due_subscribers_are_reached_unless_forced() {
        let subscribers = PeriodicSubscribers::default();
        assert!(!subscribers.reaches_any(Delivery::Forced), "no subscriber");
        let socket = SocketKey {
            session_id: "s".to_owned(),
            id: 1,
        };
        assert!(subscribers.start(socket, (), Some("0,60000")));
        assert!(
            subscribers.reaches_any(Delivery::WhenDue),
            "due before its first message"
        );
        subscribers.lock()[0].last_sent = Some(Instant::now());
        assert!(
            !subscribers.reaches_any(Delivery::WhenDue),
            "not again within its interval"
        );
        assert!(subscribers.reaches_any(Delivery::Forced));
    }

    #[test]
    fn a_message_is_made_once_per_viewer() {
        let subscribers = PeriodicSubscribers::default();
        for (id, viewer) in [(1, 'a'), (2, 'a'), (3, 'b')] {
            let socket = SocketKey {
                session_id: "s".to_owned(),
                id,
            };
            assert!(subscribers.start(socket, viewer, Some("0,1500")));
        }
        let mut made = Vec::new();
        subscribers.send(&SessionSockets::new(), Delivery::Forced, |viewer| {
            made.push(viewer);
            Some(viewer.to_string())
        });
        assert_eq!(made, ['a', 'b'], "one message per viewer");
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
