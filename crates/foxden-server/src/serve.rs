//! `serve`: running the HTTP service on the server's listeners.
//!
//! Its own accept loop instead of `axum::serve`, which gives hyper no
//! timer, so hyper's header read timeout never fires and a client could
//! hold a connection open sending a header a byte a minute (audit,
//! 2026-12-22). At most [`MAX_CONNECTIONS`] are served at once (further
//! clients wait in the listener's queue), and nothing may hold one of
//! them for nothing (audit, 2026-12-23):
//! - a request's headers must arrive within [`HEADER_READ_TIMEOUT`];
//! - a connection with no request in progress closes after
//!   [`IDLE_TIMEOUT`]: one that never sends its first bytes (the HTTP
//!   version is read before HTTP/1's header timeout starts), an idle
//!   keep-alive or an HTTP/2 connection without streams. A response
//!   counts until its body has been sent, so a paused player's stream
//!   stays open; a WebSocket's connection never closes for this;
//! - a request body must deliver its next bytes within
//!   [`BODY_READ_TIMEOUT`] (each read, not the whole upload);
//! - HTTP/2 peers are pinged, and dropped when they stop answering;
//! - one client (an IPv4 address or an IPv6 /64) holds at most
//!   [`MAX_CONNECTIONS_PER_CLIENT`]; further connections from it are
//!   closed at once. Clients on loopback, private and shared networks
//!   and the Unix socket are not counted: reverse proxies connect from
//!   there and carry many clients (`CappedClients`).
//!
//! Both places are held by the socket (`PermittedIo`), so an HTTP/1.1
//! WebSocket keeps them until it closes. An HTTP/2 connection carries
//! at most [`MAX_HTTP2_STREAMS`] requests at once.

use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::serve::Listener;
use hyper::body::Incoming;
use hyper_util::rt::TokioExecutor;
use hyper_util::rt::TokioIo;
use hyper_util::rt::TokioTimer;
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulConnection;
#[cfg(unix)]
use tokio::net::TcpListener;
use tokio::net::UnixListener;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tower_http::timeout::TimeoutBody;

use crate::TcpConnection;
#[cfg(unix)]
use crate::UnixSocketPeer;
use crate::client_connections::CappedClients;
use crate::client_connections::ClientConnections;
use crate::client_connections::ClientPermit;
use crate::connection_activity::ConnectionActivity;
use crate::connection_activity::IdleWatch;
use crate::connection_activity::TrackedBody;
use crate::no_delay_listener::NoDelayListener;
use crate::permitted_io::PermittedIo;

/// How long a request's headers may take to arrive.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a connection may stay open with no request in progress.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a request body may take to deliver its next bytes.
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How many connections are served at once, over every listener.
pub const MAX_CONNECTIONS: usize = 1024;
/// How many of them one counted client may hold.
pub const MAX_CONNECTIONS_PER_CLIENT: usize = 64;
/// How often HTTP/2 peers are pinged.
const HTTP2_KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// How long an HTTP/2 peer may take to answer a ping.
const HTTP2_KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(20);
/// How many requests one HTTP/2 connection carries at once (hyper's
/// default is 200, which times [`MAX_CONNECTIONS_PER_CLIENT`] let one
/// client run thousands; audit, 2026-12-25). Browsers open a handful.
pub const MAX_HTTP2_STREAMS: u32 = 32;

/// The limits [`serve_with`] applies.
#[derive(Debug, Clone, Copy)]
pub struct ServeLimits {
    pub header_read_timeout: Duration,
    pub idle_timeout: Duration,
    pub body_read_timeout: Duration,
    pub max_connections: usize,
    pub max_connections_per_client: usize,
    /// The clients `max_connections_per_client` counts.
    pub capped_clients: CappedClients,
}

impl Default for ServeLimits {
    fn default() -> Self {
        Self {
            header_read_timeout: HEADER_READ_TIMEOUT,
            idle_timeout: IDLE_TIMEOUT,
            body_read_timeout: BODY_READ_TIMEOUT,
            max_connections: MAX_CONNECTIONS,
            max_connections_per_client: MAX_CONNECTIONS_PER_CLIENT,
            capped_clients: CappedClients::Public,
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
///
/// # Panics
/// `limits.max_connections` is past `u32::MAX`.
pub async fn serve_with(
    app: Router,
    tcp: TcpListener,
    #[cfg(unix)] unix: Option<UnixListener>,
    shutdown: &CancellationToken,
    grace: Duration,
    limits: ServeLimits,
) -> anyhow::Result<()> {
    let all_connections =
        u32::try_from(limits.max_connections).expect("a connection limit within u32");
    let server = Server {
        app,
        limits,
        connections: Arc::new(Semaphore::new(limits.max_connections)),
        serving: Arc::new(Semaphore::new(limits.max_connections)),
        clients: Arc::new(ClientConnections::new(
            limits.max_connections_per_client,
            limits.capped_clients,
        )),
        shutdown: shutdown.clone(),
    };
    let tcp = server.accept(NoDelayListener::new(tcp), |stream, remote| Peer {
        extension: ConnectInfo(TcpConnection::of(stream, *remote)),
        address: Some(remote.ip()),
    });
    #[cfg(unix)]
    let unix = async {
        if let Some(listener) = unix {
            server
                .accept(listener, |_, _| Peer {
                    extension: UnixSocketPeer,
                    address: None,
                })
                .await;
        }
    };
    #[cfg(not(unix))]
    let unix = async {};
    tokio::join!(tcp, unix);
    // Every connection saw the cancellation and is closing; each gives
    // its permit back when it is done. Upgraded connections (WebSockets)
    // are not waited for: they end with the runtime.
    let drained = async {
        let _all = server.serving.acquire_many(all_connections).await;
    };
    tokio::select! {
        () = drained => {}
        () = tokio::time::sleep(grace) => {
            tracing::warn!("requests still running after the grace period; stopping");
        }
    }
    Ok(())
}

/// What the accept loops share.
struct Server {
    app: Router,
    limits: ServeLimits,
    /// The places under `limits.max_connections`, held by each socket.
    connections: Arc<Semaphore>,
    /// One per connection until hyper is done with it (an upgrade gives
    /// its socket away), so the shutdown can wait for them.
    serving: Arc<Semaphore>,
    clients: Arc<ClientConnections>,
    shutdown: CancellationToken,
}

/// What an accept loop knows of a connection's peer.
struct Peer<E> {
    /// Added to each of its requests.
    extension: E,
    /// Its address, when it has one to be counted by.
    address: Option<IpAddr>,
}

/// Whether a refused client was logged at warning level yet.
static REFUSAL_WARNED: AtomicBool = AtomicBool::new(false);

impl Server {
    /// Accepts `listener`'s connections until the shutdown, each request
    /// carrying the extension `peer` gives for its connection. Each
    /// request body's reads are timed, and each request is counted as in
    /// progress until its response has been sent.
    async fn accept<L, P, E>(&self, mut listener: L, peer: P)
    where
        L: Listener,
        P: Fn(&L::Io, &L::Addr) -> Peer<E>,
        E: Clone + Send + Sync + 'static,
    {
        let builder = self.builder();
        let body_read_timeout = self.limits.body_read_timeout;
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
            let Peer { extension, address } = peer(&io, &address);
            let client = match address {
                Some(address) => {
                    let Some(client) = self.clients.admit(address) else {
                        refused(address);
                        continue;
                    };
                    client
                }
                None => ClientPermit::uncounted(),
            };
            let activity = ConnectionActivity::new();
            let idle = activity.watch();
            let app = self.app.clone();
            let service = hyper::service::service_fn(move |mut request: Request<Incoming>| {
                request.extensions_mut().insert(extension.clone());
                let app = app.clone();
                let activity = activity.clone();
                let open = activity.open_request();
                async move {
                    use tower::ServiceExt;

                    let is_connect = request.method() == Method::CONNECT;
                    let request =
                        request.map(|body| Body::new(TimeoutBody::new(body_read_timeout, body)));
                    let response = app
                        .oneshot(request)
                        .await
                        .unwrap_or_else(|never| match never {});
                    let status = response.status();
                    let upgraded = status == StatusCode::SWITCHING_PROTOCOLS
                        || (is_connect && status.is_success());
                    if upgraded {
                        activity.mark_upgraded();
                    }
                    Ok::<_, Infallible>(response.map(|body| TrackedBody::new(body, open)))
                }
            });
            let io = PermittedIo::new(io, permit, client);
            let connection = builder
                .serve_connection_with_upgrades(TokioIo::new(io), service)
                .into_owned();
            // Never short: each connection served holds a place in
            // `connections` too. Without one the shutdown would only not
            // wait for it.
            let serving = Arc::clone(&self.serving).try_acquire_owned().ok();
            let shutdown = self.shutdown.clone();
            let idle_timeout = self.limits.idle_timeout;
            tokio::spawn(async move {
                drive(connection, idle, idle_timeout, &shutdown).await;
                drop(serving);
            });
        }
    }

    /// The connection builder: HTTP/1.1 and HTTP/2, with the timeouts.
    fn builder(&self) -> Builder<TokioExecutor> {
        let mut builder = Builder::new(TokioExecutor::new());
        builder
            .http1()
            .timer(TokioTimer::new())
            .header_read_timeout(self.limits.header_read_timeout);
        // The CONNECT protocol: WebSockets over HTTP/2, as axum::serve.
        builder
            .http2()
            .timer(TokioTimer::new())
            .keep_alive_interval(HTTP2_KEEP_ALIVE_INTERVAL)
            .keep_alive_timeout(HTTP2_KEEP_ALIVE_TIMEOUT)
            .max_concurrent_streams(MAX_HTTP2_STREAMS)
            .enable_connect_protocol();
        builder
    }
}

/// Logs a connection refused for its client's limit: a warning the first
/// time (a reverse proxy on a public address would be refused too), then
/// at debug level, as a flood would fill the log.
fn refused(address: IpAddr) {
    if REFUSAL_WARNED.swap(true, Ordering::Relaxed) {
        tracing::debug!(%address, "refused a connection: the client has too many open");
    } else {
        tracing::warn!(
            %address,
            limit = MAX_CONNECTIONS_PER_CLIENT,
            "refused a connection: the client has too many open (logged once; a reverse \
             proxy should connect over the Unix socket or from a local network)"
        );
    }
}

/// Runs `connection` to its end: closed gracefully when the server shuts
/// down, and when it has had no request in progress for `idle_timeout`;
/// dropped when it is still idle `idle_timeout` after that (a peer that
/// does not finish closing).
async fn drive<C>(
    connection: C,
    mut idle: IdleWatch,
    idle_timeout: Duration,
    shutdown: &CancellationToken,
) where
    C: GracefulConnection,
    C::Error: std::fmt::Display,
{
    let mut connection = std::pin::pin!(connection);
    let mut stopping = false;
    let mut closing = false;
    loop {
        tokio::select! {
            result = connection.as_mut() => {
                if let Err(error) = result {
                    tracing::trace!(%error, "connection ended with an error");
                }
                return;
            }
            () = shutdown.cancelled(), if !stopping => {
                stopping = true;
                connection.as_mut().graceful_shutdown();
            }
            () = idle.idle_for(idle_timeout) => {
                if closing {
                    tracing::debug!("dropped an idle connection that did not close");
                    return;
                }
                closing = true;
                connection.as_mut().graceful_shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Bytes;
    use axum::extract::WebSocketUpgrade;
    use axum::response::Response;
    use axum::routing;
    use hyper::client::conn::http2;
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    use super::*;

    /// A server of `limits` answering "ok" at `/` and the length of what
    /// is posted to `/upload`; its address and shutdown.
    async fn start(limits: ServeLimits) -> (std::net::SocketAddr, CancellationToken) {
        let app = Router::new()
            .route("/", routing::get(|| async { "ok" }))
            .route(
                "/upload",
                routing::post(|body: Bytes| async move { body.len().to_string() }),
            )
            .route("/socket", routing::get(socket));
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

    /// A WebSocket that stays open until its client goes away.
    async fn socket(upgrade: WebSocketUpgrade) -> Response {
        upgrade
            .on_upgrade(|mut socket| async move { while let Some(Ok(_)) = socket.recv().await {} })
    }

    /// An HTTP/1.1 WebSocket handshake for `/socket`.
    const SOCKET_REQUEST: &[u8] = b"GET /socket HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\n\
        Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
        Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";

    /// Reads what the server sends until it closes or `wait` passes.
    async fn read_for(stream: &mut TcpStream, wait: Duration) -> Option<String> {
        let mut text = Vec::new();
        let read = tokio::time::timeout(wait, stream.read_to_end(&mut text)).await;
        read.ok()
            .map(|_| String::from_utf8_lossy(&text).into_owned())
    }

    /// A keep-alive `GET /`.
    const KEPT_REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";

    /// Sends `GET /` on `stream` and reads the start of the answer,
    /// leaving the connection open.
    async fn answered(stream: &mut TcpStream) -> String {
        stream.write_all(KEPT_REQUEST).await.expect("sent");
        let mut buffer = [0_u8; 256];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .expect("answered in time")
            .expect("read");
        String::from_utf8_lossy(&buffer[..read]).into_owned()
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

    #[tokio::test]
    async fn web_sockets_keep_their_connection_place() {
        let limits = ServeLimits {
            max_connections: 1,
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let mut socket = TcpStream::connect(address).await.expect("connect");
        socket.write_all(SOCKET_REQUEST).await.expect("sent");
        let mut buffer = [0_u8; 256];
        let read = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buffer))
            .await
            .expect("answered in time")
            .expect("read");
        let answer = String::from_utf8_lossy(&buffer[..read]).into_owned();
        assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
        let request = b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        let mut second = TcpStream::connect(address).await.expect("connect");
        second.write_all(request).await.expect("sent");
        assert!(
            read_for(&mut second, Duration::from_millis(300))
                .await
                .is_none(),
            "not served while the WebSocket is open"
        );
        drop(socket);
        let answer = read_for(&mut second, Duration::from_secs(5))
            .await
            .expect("served once the WebSocket closed");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        shutdown.cancel();
    }

    #[tokio::test]
    async fn silent_connections_close_and_free_their_permit() {
        let limits = ServeLimits {
            idle_timeout: Duration::from_millis(200),
            max_connections: 1,
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let mut silent = TcpStream::connect(address).await.expect("connect");
        let closed = read_for(&mut silent, Duration::from_secs(5)).await;
        assert_eq!(
            closed.as_deref(),
            Some(""),
            "closed without an answer before sending anything"
        );
        let mut next = TcpStream::connect(address).await.expect("connect");
        let answer = answered(&mut next).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        shutdown.cancel();
    }

    #[tokio::test]
    async fn idle_http2_connections_close() {
        let limits = ServeLimits {
            idle_timeout: Duration::from_millis(200),
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let stream = TcpStream::connect(address).await.expect("connect");
        let (mut sender, connection) = http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
            .await
            .expect("HTTP/2 handshake");
        let connection = tokio::spawn(connection);
        let request = Request::get("http://x/")
            .body(Body::empty())
            .expect("request");
        let response = sender.send_request(request).await.expect("a response");
        assert_eq!(response.status(), StatusCode::OK);
        drop(response);
        let ended = tokio::time::timeout(Duration::from_secs(5), connection).await;
        assert!(ended.is_ok(), "the server closed the idle connection");
        shutdown.cancel();
    }

    #[tokio::test]
    async fn slow_request_bodies_are_cut_off() {
        let limits = ServeLimits {
            body_read_timeout: Duration::from_millis(200),
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(b"POST /upload HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nab")
            .await
            .expect("sent");
        let answer = read_for(&mut stream, Duration::from_secs(5))
            .await
            .expect("answered and closed");
        assert!(!answer.starts_with("HTTP/1.1 200"), "{answer}");
        let mut whole = TcpStream::connect(address).await.expect("connect");
        whole
            .write_all(
                b"POST /upload HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 4\r\n\r\nabcd",
            )
            .await
            .expect("sent");
        let answer = read_for(&mut whole, Duration::from_secs(5))
            .await
            .expect("answered");
        assert!(
            answer.starts_with("HTTP/1.1 200") && answer.ends_with("\r\n\r\n4"),
            "{answer}"
        );
        shutdown.cancel();
    }

    /// A connection to `server` from `local` (another loopback address).
    #[cfg(target_os = "linux")]
    async fn connect_from(local: &str, server: std::net::SocketAddr) -> TcpStream {
        let socket = tokio::net::TcpSocket::new_v4().expect("socket");
        let local: std::net::SocketAddr = format!("{local}:0").parse().expect("address");
        socket.bind(local).expect("bind");
        socket.connect(server).await.expect("connect")
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn one_client_cannot_take_every_connection() {
        let limits = ServeLimits {
            max_connections_per_client: 2,
            capped_clients: CappedClients::All,
            ..ServeLimits::default()
        };
        let (address, shutdown) = start(limits).await;
        let mut held = Vec::new();
        for _ in 0..2 {
            let mut stream = connect_from("127.0.0.1", address).await;
            let answer = answered(&mut stream).await;
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            held.push(stream);
        }
        let mut third = connect_from("127.0.0.1", address).await;
        // The request may not reach a socket closed at once.
        let _ = third.write_all(KEPT_REQUEST).await;
        let refused = read_for(&mut third, Duration::from_secs(5)).await;
        assert!(
            refused.as_deref().is_none_or(str::is_empty),
            "closed without an answer: {refused:?}"
        );
        let mut other = connect_from("127.0.0.2", address).await;
        let answer = answered(&mut other).await;
        assert!(
            answer.starts_with("HTTP/1.1 200"),
            "another client: {answer}"
        );
        drop(held.pop());
        // The closed connection's place is given back when the server
        // sees it close.
        let mut again = None;
        for _ in 0..50 {
            let mut stream = connect_from("127.0.0.1", address).await;
            let _ = stream.write_all(KEPT_REQUEST).await;
            let mut buffer = [0_u8; 64];
            let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer)).await;
            if let Ok(Ok(read)) = read
                && read > 0
            {
                again = Some(String::from_utf8_lossy(&buffer[..read]).into_owned());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let again = again.expect("a place came free");
        assert!(again.starts_with("HTTP/1.1 200"), "{again}");
        shutdown.cancel();
    }
}
