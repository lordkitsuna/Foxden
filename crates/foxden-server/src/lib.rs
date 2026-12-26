//! Server wiring (L5): the HTTP service around the API and web client.

mod app;
mod client_connections;
mod client_origin_layer;
mod compression;
mod connection_activity;
mod cors;
mod forwarded_headers;
mod import_summary;
mod known_proxies;
mod no_delay_listener;
mod permitted_io;
mod proxy_cache;
mod relative_uri;
mod request_rewrite;
mod serve;
mod shell_state;
#[cfg(unix)]
mod socket_file;
mod tcp_connection;
mod unix_socket_peer;
#[cfg(unix)]
mod unix_socket_settings;

pub use app::app;
pub use client_connections::CappedClients;
pub use forwarded_headers::Forwarded;
pub use import_summary::ImportSummary;
pub use import_summary::import_installation;
pub use known_proxies::IpFamilies;
pub use known_proxies::KnownProxies;
pub use serve::MAX_CONNECTIONS;
pub use serve::ServeLimits;
pub use serve::serve;
pub use serve::serve_with;
#[cfg(unix)]
pub use socket_file::SocketFile;
pub use tcp_connection::TcpConnection;
pub use unix_socket_peer::UnixSocketPeer;
#[cfg(unix)]
pub use unix_socket_settings::UnixSocketSettings;
