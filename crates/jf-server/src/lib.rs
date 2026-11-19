//! Server wiring (L5): the HTTP service around the API and web client.

mod app;
mod cors;
mod relative_uri;
mod request_rewrite;
mod shell_state;
mod web_client;

pub use app::app;
