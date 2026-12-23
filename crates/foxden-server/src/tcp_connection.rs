//! `TcpConnection`: both ends of a TCP connection, captured when it is
//! accepted (Kestrel's `RemoteIpAddress` and `LocalIpAddress`).

use std::net::SocketAddr;

use axum::extract::connect_info::Connected;
use axum::serve::IncomingStream;
use tokio::net::TcpListener;
use tokio::net::TcpStream;

use crate::no_delay_listener::NoDelayListener;

/// The client's and the server's address of one TCP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpConnection {
    pub remote: SocketAddr,
    /// `None` when the socket cannot report it.
    pub local: Option<SocketAddr>,
}

impl Connected<IncomingStream<'_, TcpListener>> for TcpConnection {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

/// The listener `serve` uses.
impl Connected<IncomingStream<'_, NoDelayListener>> for TcpConnection {
    fn connect_info(stream: IncomingStream<'_, NoDelayListener>) -> Self {
        Self::of(stream.io(), *stream.remote_addr())
    }
}

impl TcpConnection {
    pub(crate) fn of(stream: &TcpStream, remote: SocketAddr) -> Self {
        Self {
            remote,
            local: stream.local_addr().ok(),
        }
    }
}
