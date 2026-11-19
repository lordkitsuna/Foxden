//! Server binary: wiring, startup, scheduled tasks (L5).

use std::env;
use std::net::SocketAddr;
use std::path::Path;

use anyhow::Context;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

/// The environment variable `name`, or `default` when unset.
fn env_or(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.to_owned())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let web_dir = env_or("JF_WEB_DIR", "crates/jf-web/dist");
    let bind: SocketAddr = env_or("JF_BIND", "127.0.0.1:8096")
        .parse()
        .context("JF_BIND must be a valid address:port")?;

    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("bind {bind}"))?;
    tracing::info!(%bind, web_dir, "listening");
    axum::serve(listener, jf_server::app(Path::new(&web_dir))).await?;
    Ok(())
}
