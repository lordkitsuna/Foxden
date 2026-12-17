//! `NoDelayListener`: the TCP listener `serve` uses, setting
//! `TCP_NODELAY` on every connection it accepts. Without it Nagle's
//! algorithm may hold a response's last small packet until the client
//! acknowledges the one before, and clients delay their
//! acknowledgements (up to 40 ms on Linux). Behind nginx the Unix
//! socket has no such delay.

use std::io;
use std::net::SocketAddr;

use axum::serve::Listener;
use tokio::net::TcpListener;
use tokio::net::TcpStream;

/// A TCP listener whose connections send without delay.
#[derive(Debug)]
pub struct NoDelayListener {
    inner: TcpListener,
}

impl NoDelayListener {
    #[must_use]
    pub const fn new(inner: TcpListener) -> Self {
        Self { inner }
    }
}

impl Listener for NoDelayListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    /// axum's accept (it logs and retries failures), then the option.
    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        let (stream, address) = Listener::accept(&mut self.inner).await;
        if let Err(error) = stream.set_nodelay(true) {
            tracing::debug!(%error, "cannot set TCP_NODELAY");
        }
        (stream, address)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepted_connections_send_without_delay() {
        let plain = TcpListener::bind("127.0.0.1:0").await.expect("a listener");
        let address = plain.local_addr().expect("its address");
        let mut listener = NoDelayListener::new(plain);
        let client = TcpStream::connect(address);
        let ((accepted, _), _client) = tokio::join!(listener.accept(), client);
        assert!(
            accepted.nodelay().expect("the option reads"),
            "TCP_NODELAY is on"
        );
    }
}
