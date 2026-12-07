//! `UnixSocketPeer`: the marker of requests that came in on the Unix
//! socket.

/// Marks requests that arrived on the Unix socket (added as an extension
/// by the socket's server).
#[derive(Debug, Clone, Copy)]
pub struct UnixSocketPeer;
