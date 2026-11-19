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

#[cfg(unix)]
use axum::Extension;
use axum::Router;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_core::ServerIdentity;
use jf_core::ServerPaths;
use jf_db::Database;
#[cfg(unix)]
use jf_server::SocketFile;
#[cfg(unix)]
use jf_server::UnixSocketPeer;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio_util::sync::CancellationToken;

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
    if config.network().enable_https {
        tracing::warn!(
            "EnableHttps is set but this server does not do TLS; put a reverse proxy in front (docs/deployment.md)"
        );
    }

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
    #[cfg(unix)]
    let unix_socket = bind_unix_socket(&options, &paths)?;
    let identity =
        ServerIdentity::load_or_create(&paths.data_dir).context("loading the server id")?;
    let state = AppState {
        config: Arc::new(config),
        database: database.clone(),
        identity: Arc::new(identity),
    };
    let mut supervisor = TaskSupervisor::new();
    let shutdown = supervisor.shutdown_token();
    spawn_signal_watch(&mut supervisor);

    let app = jf_server::app(state, &paths.web_dir);
    #[cfg(unix)]
    let (unix_listener, _socket_file) = unix_socket.unzip();
    serve(
        app,
        listener,
        #[cfg(unix)]
        unix_listener,
        &shutdown,
    )
    .await?;

    supervisor.shutdown(SHUTDOWN_GRACE).await;
    database.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// Binds the Unix socket when it is enabled.
#[cfg(unix)]
fn bind_unix_socket(
    options: &StartupOptions,
    paths: &ServerPaths,
) -> anyhow::Result<Option<(UnixListener, SocketFile)>> {
    let Some(settings) = options.unix_socket()? else {
        return Ok(None);
    };
    let (listener, file) = settings
        .bind(&paths.config_dir)
        .context("binding the Unix socket")?;
    tracing::info!(path = %file.path().display(), "listening on a Unix socket");
    Ok(Some((listener, file)))
}

/// Serves `app` on every listener until `shutdown` is cancelled and the
/// in-flight requests finish, or the grace period after it runs out.
async fn serve(
    app: Router,
    tcp: TcpListener,
    #[cfg(unix)] unix: Option<UnixListener>,
    shutdown: &CancellationToken,
) -> anyhow::Result<()> {
    let tcp =
        axum::serve(tcp, app.clone()).with_graceful_shutdown(shutdown.clone().cancelled_owned());
    let tcp = async { tcp.await.context("serving HTTP") };
    #[cfg(unix)]
    let unix = async {
        match unix {
            Some(listener) => axum::serve(listener, app.layer(Extension(UnixSocketPeer)))
                .with_graceful_shutdown(shutdown.clone().cancelled_owned())
                .await
                .context("serving the Unix socket"),
            None => Ok(()),
        }
    };
    #[cfg(not(unix))]
    let unix = async {
        drop(app);
        anyhow::Ok(())
    };
    let deadline = async {
        shutdown.cancelled().await;
        tokio::time::sleep(SHUTDOWN_GRACE).await;
    };
    tokio::select! {
        result = async { tokio::try_join!(tcp, unix) } => result.map(|_| ()),
        () = deadline => {
            tracing::warn!("requests still running after the grace period; stopping");
            Ok(())
        }
    }
}

/// Starts the task that turns SIGINT/SIGTERM into a shutdown.
fn spawn_signal_watch(supervisor: &mut TaskSupervisor) {
    // Cancels the root token: a task's own token is a child, and cancelling
    // a child does not reach its parent.
    let root = supervisor.shutdown_token();
    supervisor.spawn("shutdown-signal", |token| async move {
        tokio::select! {
            () = shutdown_signal::shutdown_signal() => root.cancel(),
            () = token.cancelled() => {}
        }
        Ok(())
    });
}
