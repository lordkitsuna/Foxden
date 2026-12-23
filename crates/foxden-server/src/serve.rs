//! `serve`: running the HTTP service on the server's listeners.
//!
//! Its own accept loop instead of `axum::serve`, which gives hyper no
//! timer, so hyper's header read timeout never fires and a client could
//! hold a connection open sending a header a byte a minute (audit,
//! 2026-12-22). Here a request's headers must arrive within
//! [`HEADER_READ_TIMEOUT`] (an idle keep-alive connection closes after
//! it too), and at most [`MAX_CONNECTIONS`] are served at once; further
//! clients wait in the listener's queue.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use axum::serve::Listener;
use hyper::body::Incoming;
use hyper_util::rt::TokioExecutor;
use hyper_util::rt::TokioIo;
use hyper_util::rt::TokioTimer;
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::TcpConnection;
#[cfg(unix)]
use crate::UnixSocketPeer;
use crate::no_delay_listener::NoDelayListener;

/// How long a request's headers may take to arrive.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How many connections are served at once, over every listener.
pub const MAX_CONNECTIONS: usize = 1024;

/// The limits [`serve_with`] applies.
#[derive(Debug, Clone, Copy)]
pub struct ServeLimits {
    pub header_read_timeout: Duration,
    pub max_connections: usize,
}

impl Default for ServeLimits {
    fn default() -> Self {
        Self {
            header_read_timeout: HEADER_READ_TIMEOUT,
            max_connections: MAX_CONNECTIONS,
        }
    }
}

/// Serves `app` on every listener until `shutdown` is cancelled and the
/// in-flight requests finish, or `grace` after the cancellation runs out.
/// TCP requests carry their `ConnectInfo<TcpConnection>`; socket requests
/// are marked with `UnixSocketPeer`.
///
/// # Errors
/// None so far: accepting retries what fails (axum's `Listener`).
pub async fn serve(
    app: Router,
    tcp: TcpListener,
    #[cfg(unix)] unix: Option<UnixListener>,
    shutdown: &CancellationToken,
    grace: Duration,
) -> anyhow::Result<()> {
    serve_with(
        app,
        tcp,
        #[cfg(unix)]
        unix,
        shutdown,
        grace,
        ServeLimits::default(),
    )
    .await
}

/// [`serve`] with other limits (tests).
///
/// # Errors
/// As [`serve`].
pub async fn serve_with(
    app: Router,
    tcp: TcpListener,
    #[cfg(unix)] unix: Option<UnixListener>,
    shutdown: &CancellationToken,
    grace: Duration,
    limits: ServeLimits,
) -> anyhow::Result<()> {
    let server = Server {
        app,
        header_read_timeout: limits.header_read_timeout,
        connections: Arc::new(Semaphore::new(limits.max_connections)),
        graceful: GracefulShutdown::new(),
        shutdown: shutdown.clone(),
    };
    let tcp = server.accept(NoDelayListener::new(tcp), |stream, remote| {
        ConnectInfo(TcpConnection::of(stream, *remote))
    });
    #[cfg(unix)]
    let unix = async {
        if let Some(listener) = unix {
            server.accept(listener, |_, _| UnixSocketPeer).await;
        }
    };
    #[cfg(not(unix))]
    let unix = async {};
    tokio::join!(tcp, unix);
    let deadline = async {
        tokio::time::sleep(grace).await;
    };
    tokio::select! {
        () = server.graceful.shutdown() => {}
        () = deadline => {
            tracing::warn!("requests still running after the grace period; stopping");
        }
    }
    Ok(())
}

/// What the accept loops share.
struct Server {
    app: Router,
    header_read_timeout: Duration,
    connections: Arc<Semaphore>,
    graceful: GracefulShutdown,
    shutdown: CancellationToken,
}

impl Server {
    /// Accepts `listener`'s connections until the shutdown, each request
    /// carrying the extension `mark` gives for its connection.
    async fn accept<L, M, E>(&self, mut listener: L, mark: M)
    where
        L: Listener,
        M: Fn(&L::Io, &L::Addr) -> E,
        E: Clone + Send + Sync + 'static,
    {
        let mut builder = Builder::new(TokioExecutor::new());
        builder
            .http1()
            .timer(TokioTimer::new())
            .header_read_timeout(self.header_read_timeout);
        // The CONNECT protocol: WebSockets over HTTP/2, as axum::serve.
        builder
            .http2()
            .timer(TokioTimer::new())
            .enable_connect_protocol();
        loop {
            let permit = tokio::select! {
                permit = Arc::clone(&self.connections).acquire_owned() => {
                    permit.expect("the semaphore is never closed")
                }
                () = self.shutdown.cancelled() => return,
            };
            let (io, address) = tokio::select! {
                accepted = listener.accept() => accepted,
                () = self.shutdown.cancelled() => return,
            };
            let extension = mark(&io, &address);
            let app = self.app.clone();
            let service = hyper::service::service_fn(move |mut request: Request<Incoming>| {
                request.extensions_mut().insert(extension.clone());
                let app = app.clone();
                async move {
                    use tower::ServiceExt;
                    let response = app.oneshot(request.map(Body::new)).await;
                    Ok::<_, Infallible>(response.unwrap_or_else(|never| match never {}))
                }
            });
            let connection = builder
                .serve_connection_with_upgrades(TokioIo::new(io), service)
                .into_owned();
            let watched = self.graceful.watch(connection);
            tokio::spawn(async move {
                if let Err(error) = watched.await {
                    tracing::trace!(%error, "connection ended with an error");
                }
                drop(permit);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::routing;
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    use super::*;

    /// A server of `limits` answering "ok"; its address and shutdown.
    async fn start(limits: ServeLimits) -> (std::net::SocketAddr, CancellationToken) {
        let app = Router::new().route("/", routing::get(|| async { "ok" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        tokio::spawn(async move {
            serve_with(
                app,
                listener,
                #[cfg(unix)]
                None,
                &stop,
                Duration::from_secs(1),
                limits,
            )
            .await
        });
        (address, shutdown)
    }

    /// Reads what the server sends until it closes or `wait` passes.
    async fn read_for(stream: &mut TcpStream, wait: Duration) -> Option<String> {
        let mut text = Vec::new();
        let read = tokio::time::timeout(wait, stream.read_to_end(&mut text)).await;
        read.ok()
            .map(|_| String::from_utf8_lossy(&text).into_owned())
    }

    #[tokio::test]
    async fn slow_headers_are_cut_off() {
        let limits = ServeLimits {
            header_read_timeout: Duration::from_millis(200),
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream.write_all(b"GET / HTTP/1.1\r\n").await.expect("sent");
        let closed = read_for(&mut stream, Duration::from_secs(5)).await;
        assert!(closed.is_some(), "the server closed the connection");
        shutdown.cancel();
    }

    #[tokio::test]
    async fn connections_past_the_limit_wait() {
        let limits = ServeLimits {
            max_connections: 1,
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let request = b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        let first = TcpStream::connect(address).await.expect("connect");
        // Accepted before the second.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut second = TcpStream::connect(address).await.expect("connect");
        second.write_all(request).await.expect("sent");
        assert!(
            read_for(&mut second, Duration::from_millis(300))
                .await
                .is_none(),
            "not served while the first is open"
        );
        drop(first);
        let answer = read_for(&mut second, Duration::from_secs(5))
            .await
            .expect("served once the first closed");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        shutdown.cancel();
    }
}
