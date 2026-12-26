//! `PermittedIo`: a connection's socket together with the places it
//! takes under the server's limits (`serve`).
//!
//! The places live as long as the socket, not as long as hyper's
//! connection future: an HTTP/1.1 WebSocket upgrade resolves the future
//! and hands the socket to the upgraded connection, which keeps it (and
//! so the places) until the WebSocket ends. Freed with the future, every
//! WebSocket would escape `MAX_CONNECTIONS` and the per-client limit
//! (audit, 2026-12-25).

use std::io;
use std::io::IoSlice;
use std::pin::Pin;
use std::task::Context;
use std::task::Poll;

use tokio::io::AsyncRead;
use tokio::io::AsyncWrite;
use tokio::io::ReadBuf;
use tokio::sync::OwnedSemaphorePermit;

use crate::client_connections::ClientPermit;

/// A socket holding its connection's place and its client's place.
#[derive(Debug)]
pub struct PermittedIo<I> {
    io: I,
    _connection: OwnedSemaphorePermit,
    _client: ClientPermit,
}

impl<I> PermittedIo<I> {
    /// `io` holding `connection` and `client` until it is dropped.
    pub const fn new(io: I, connection: OwnedSemaphorePermit, client: ClientPermit) -> Self {
        Self {
            io,
            _connection: connection,
            _client: client,
        }
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for PermittedIo<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_read(context, buffer)
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for PermittedIo<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().io).poll_write(context, buffer)
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(context)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffers: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().io).poll_write_vectored(context, buffers)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}
