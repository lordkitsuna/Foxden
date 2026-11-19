//! Server binary: wiring, startup, scheduled tasks (L5).

mod logging;
mod shutdown_signal;
mod startup_options;
mod task_supervisor;

use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use std::sync::Arc;

use jf_api::AppState;
use jf_api::ConfigStore;
use jf_core::ServerPaths;
use jf_db::Database;
use tokio::net::TcpListener;

use crate::startup_options::StartupOptions;
use crate::task_supervisor::TaskSupervisor;

/// Database connections in the pool.
const DATABASE_CONNECTIONS: u32 = 16;
/// How long in-flight requests and tasks get to finish at shutdown.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let options = StartupOptions::parse();
    let paths = ServerPaths::new(
        &options.data_dir(),
        options.config_dir.as_deref(),
        options.cache_dir.as_deref(),
        options.log_dir.as_deref(),
        &options.web_dir,
    );
    paths.create_dirs().context("creating server folders")?;
    let config = ConfigStore::open(&paths.config_dir).context("loading configuration")?;
    let retention_days = usize::try_from(config.server().log_file_retention_days).unwrap_or(1);
    let _log_guard = logging::init(&paths.log_dir, retention_days)?;
    tracing::info!(?paths, "starting");

    let database = Database::connect(&options.database_url, DATABASE_CONNECTIONS)
        .await
        .context("connecting to PostgreSQL and migrating")?;
    tracing::info!("database ready");

    let port =
        u16::try_from(config.network().internal_http_port).context("HTTP port out of range")?;
    let bind = options
        .bind
        .unwrap_or_else(|| SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)));
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(%bind, "listening");
    let state = AppState {
        config: Arc::new(config),
        database: database.clone(),
    };
    let mut supervisor = TaskSupervisor::new();
    let shutdown = supervisor.shutdown_token();
    // Cancels the root token: a task's own token is a child, and cancelling
    // a child does not reach its parent.
    let root = shutdown.clone();
    supervisor.spawn("shutdown-signal", |token| async move {
        tokio::select! {
            () = shutdown_signal::shutdown_signal() => root.cancel(),
            () = token.cancelled() => {}
        }
        Ok(())
    });

    let server = axum::serve(listener, jf_server::app(state, &paths.web_dir))
        .with_graceful_shutdown(shutdown.clone().cancelled_owned());
    // After the signal, in-flight requests get SHUTDOWN_GRACE to finish.
    let deadline = async {
        shutdown.cancelled().await;
        tokio::time::sleep(SHUTDOWN_GRACE).await;
    };
    tokio::select! {
        result = server => result.context("serving HTTP")?,
        () = deadline => tracing::warn!("requests still running after the grace period; stopping"),
    }

    supervisor.shutdown(SHUTDOWN_GRACE).await;
    database.close().await;
    tracing::info!("stopped");
    Ok(())
}
