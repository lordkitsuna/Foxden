//! Server wiring (L5): the HTTP service around the API and web client.

mod app;
mod cors;
mod relative_uri;
mod request_rewrite;
mod shell_state;
#[cfg(unix)]
mod socket_file;
#[cfg(unix)]
mod unix_socket_settings;
mod web_client;

pub use app::app;
#[cfg(unix)]
pub use socket_file::SocketFile;
#[cfg(unix)]
pub use unix_socket_settings::UnixSocketSettings;
