//! Server wiring (L5): the HTTP service around the API and web client.

mod app;
mod client_origin_layer;
mod cors;
mod forwarded_headers;
mod known_proxies;
mod proxy_cache;
mod relative_uri;
mod request_rewrite;
mod serve;
mod shell_state;
#[cfg(unix)]
mod socket_file;
mod tcp_connection;
#[cfg(unix)]
mod unix_socket_settings;
mod web_client;

pub use app::app;
pub use forwarded_headers::Forwarded;
pub use known_proxies::IpFamilies;
pub use known_proxies::KnownProxies;
pub use serve::serve;
#[cfg(unix)]
pub use socket_file::SocketFile;
pub use tcp_connection::TcpConnection;
#[cfg(unix)]
pub use unix_socket_settings::UnixSocketSettings;

/// Marks requests that arrived on the Unix socket (added as an extension
/// by the socket's server).
#[derive(Debug, Clone, Copy)]
pub struct UnixSocketPeer;
