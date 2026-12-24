//! `ConnectionActivity`: whether a connection has requests open, so that
//! `serve` can close one that has had none for a while (a client that
//! never sends its first bytes, an HTTP/2 connection without streams).

use std::pin::Pin;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;

use axum::body::Body;
use axum::body::Bytes;
use hyper::body::Frame;
use hyper::body::SizeHint;
use tokio::sync::watch;

/// What a connection is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Activity {
    /// Requests whose response has not been sent whole (or dropped).
    open_requests: usize,
    /// A request switched protocols (a WebSocket, also over HTTP/2): the
    /// connection is the socket's from then on, and never idle.
    upgraded: bool,
}

impl Activity {
    const fn is_idle(&self) -> bool {
        self.open_requests == 0 && !self.upgraded
    }
}

/// The requests' side of a connection's activity.
#[derive(Debug, Clone)]
pub struct ConnectionActivity {
    activity: watch::Sender<Activity>,
}

impl ConnectionActivity {
    #[must_use]
    pub fn new() -> Self {
        Self {
            activity: watch::Sender::new(Activity::default()),
        }
    }

    /// The connection's side: a watch for it being idle.
    #[must_use]
    pub fn watch(&self) -> IdleWatch {
        IdleWatch {
            activity: self.activity.subscribe(),
        }
    }

    /// Counts a request open until the returned value is dropped.
    #[must_use]
    pub fn open_request(&self) -> OpenRequest {
        self.activity
            .send_modify(|activity| activity.open_requests += 1);
        OpenRequest {
            activity: self.activity.clone(),
        }
    }

    /// Marks the connection as taken over by an upgraded protocol.
    pub fn mark_upgraded(&self) {
        self.activity
            .send_modify(|activity| activity.upgraded = true);
    }
}

impl Default for ConnectionActivity {
    fn default() -> Self {
        Self::new()
    }
}

/// A request counted as open.
#[derive(Debug)]
pub struct OpenRequest {
    activity: watch::Sender<Activity>,
}

impl Drop for OpenRequest {
    fn drop(&mut self) {
        self.activity.send_modify(|activity| {
            activity.open_requests = activity.open_requests.saturating_sub(1);
        });
    }
}

/// Waits for a connection to be idle.
#[derive(Debug)]
pub struct IdleWatch {
    activity: watch::Receiver<Activity>,
}

impl IdleWatch {
    /// Completes once the connection has had no open request for
    /// `timeout` without a break (never once its requests' side is gone,
    /// which only happens with the connection).
    pub async fn idle_for(&mut self, timeout: Duration) {
        loop {
            if self.activity.wait_for(Activity::is_idle).await.is_err() {
                return std::future::pending().await;
            }
            tokio::select! {
                () = tokio::time::sleep(timeout) => return,
                changed = self.activity.changed() => {
                    if changed.is_err() {
                        return std::future::pending().await;
                    }
                }
            }
        }
    }
}

/// A response body that keeps its request counted as open until it has
/// been sent or dropped: a stream a paused player stops reading is still
/// a request in progress.
#[derive(Debug)]
pub struct TrackedBody {
    body: Body,
    _request: OpenRequest,
}

impl TrackedBody {
    #[must_use]
    pub const fn new(body: Body, request: OpenRequest) -> Self {
        Self {
            body,
            _request: request,
        }
    }
}

impl hyper::body::Body for TrackedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        hyper::body::Body::poll_frame(Pin::new(&mut self.get_mut().body), context)
    }

    fn is_end_stream(&self) -> bool {
        hyper::body::Body::is_end_stream(&self.body)
    }

    fn size_hint(&self) -> SizeHint {
        hyper::body::Body::size_hint(&self.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The idle time watched for.
    const WAIT: Duration = Duration::from_millis(50);
    /// How long a busy connection is watched (it is never idle).
    const BUSY: Duration = Duration::from_millis(300);
    /// How long an idle one may take to be seen, on a loaded machine.
    const IDLE: Duration = Duration::from_secs(5);

    /// Whether `watch` reports idle within `within`.
    async fn idle_within(watch: &mut IdleWatch, within: Duration) -> bool {
        tokio::time::timeout(within, watch.idle_for(WAIT))
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_connection_without_requests_is_idle() {
        let activity = ConnectionActivity::new();
        let mut watch = activity.watch();
        assert!(idle_within(&mut watch, IDLE).await, "nothing ever opened");
    }

    #[tokio::test]
    async fn open_requests_keep_it_busy() {
        let activity = ConnectionActivity::new();
        let mut watch = activity.watch();
        let request = activity.open_request();
        assert!(!idle_within(&mut watch, BUSY).await, "a request is open");
        let body = TrackedBody::new(Body::empty(), request);
        assert!(!idle_within(&mut watch, BUSY).await, "its body is not sent");
        drop(body);
        assert!(idle_within(&mut watch, IDLE).await, "all done");
    }

    #[tokio::test]
    async fn upgraded_connections_are_never_idle() {
        let activity = ConnectionActivity::new();
        let mut watch = activity.watch();
        drop(activity.open_request());
        activity.mark_upgraded();
        assert!(
            !idle_within(&mut watch, BUSY).await,
            "a WebSocket's connection"
        );
    }
}
