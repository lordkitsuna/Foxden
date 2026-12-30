//! Server binary: wiring, startup, scheduled tasks (L5).

mod driver_environment;
mod import_options;
mod logging;
mod server_lock;
mod shutdown_signal;
mod startup_options;
mod task_supervisor;

use std::env;
use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use foxden_os::LockOutcome;
use foxden_os::Notice;
use foxden_os::SystemdNotifier;
use foxden_os::heap_trim::HeapTrimmer;
use std::sync::Arc;

use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_api::trickplay_storage;
use foxden_core::ServerIdentity;
use foxden_core::ServerPaths;
use foxden_db::Database;
use foxden_library::scan::MonitorSettings;
#[cfg(unix)]
use foxden_server::SocketFile;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio_util::sync::CancellationToken;

use crate::import_options::ImportOptions;
use crate::logging::LogPruning;
use crate::startup_options::StartupOptions;
use crate::task_supervisor::TaskSupervisor;

const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);
/// How long blocking work left on the runtime may still run at exit.
const RUNTIME_GRACE: Duration = Duration::from_secs(5);

// A release build with the AGPL-3.0 JPEG XL backend runs for others, so
// it must offer them its source (ADR 0008): the About page links to it.
#[cfg(all(feature = "jxl-rust", not(debug_assertions)))]
const _: () = assert!(
    matches!(option_env!("FOXDEN_SOURCE_URL"), Some(url) if !url.is_empty()),
    "a release build with `jxl-rust` needs FOXDEN_SOURCE_URL: where this version's source is published (ADR 0008)"
);

fn main() -> anyhow::Result<()> {
    let arguments: Vec<OsString> = env::args_os().collect();
    if arguments
        .get(1)
        .is_some_and(|argument| argument == "import")
    {
        return ImportOptions::parse_from(&arguments[1..]).run();
    }
    let options = StartupOptions::parse();
    let paths = server_paths(&options)?;
    // Before any thread starts: a lock binds the threads started after it.
    let lock = server_lock::lock(&options, &paths)?;
    let config = ConfigStore::open(&paths.config_dir).context("loading configuration")?;
    // Before any thread starts too: it sets environment variables.
    let anv_debug = driver_environment::apply(&config.transcoding());
    let runtime = tokio::runtime::Runtime::new().context("starting the async runtime")?;
    let locked = lock == LockOutcome::Locked;
    let restart = runtime.block_on(run(options, paths, lock, config, anv_debug));
    // Dropping the runtime would wait for every blocking task without
    // end (a file copy, a hash of a large file); `run` gave its own work
    // the grace period already.
    runtime.shutdown_timeout(RUNTIME_GRACE);
    let restart = restart?;
    if !restart {
        Ok(())
    } else if locked && SystemdNotifier::from_environment().is_some() {
        // A fresh start from systemd, so the new process locks anew.
        std::process::exit(server_lock::RESTART_EXIT_STATUS)
    } else {
        restart_process()
    }
}

/// The server's folders from the startup options, the cache folder and
/// the trickplay folder from the configuration when it names them
/// (`CachePath`, as Jellyfin: before `--cachedir`; ADR 0070, ADR 0071).
fn server_paths(options: &StartupOptions) -> anyhow::Result<ServerPaths> {
    let paths = ServerPaths::new(
        &options.data_dir(),
        options.config_dir.as_deref(),
        options.cache_dir.as_deref(),
        options.log_dir.as_deref(),
        &options.web_dir,
    );
    let configured = configured_cache_dir(&paths.config_dir);
    let paths = match configured {
        Some(cache_dir) => ServerPaths::new(
            &options.data_dir(),
            options.config_dir.as_deref(),
            Some(&cache_dir),
            options.log_dir.as_deref(),
            &options.web_dir,
        ),
        None => paths,
    };
    paths.create_dirs().context("creating server folders")?;
    let trickplay = trickplay_storage::resolve(&paths).context("choosing the trickplay folder")?;
    Ok(paths.with_trickplay(trickplay))
}

/// The configuration's `CachePath`, when it names one; read without
/// writing (the configuration is opened, defaults written, after the
/// lock).
fn configured_cache_dir(config_dir: &Path) -> Option<PathBuf> {
    let cache_path = foxden_api::configured_cache_path(config_dir)?;
    Some(PathBuf::from(cache_path))
}

/// Restores the backup `POST /Backup/Restore` asked for, before anything
/// runs (ADR 0029); the configuration is then read again.
async fn reopen_after_restore(
    paths: &ServerPaths,
    database: &Database,
    config: ConfigStore,
) -> anyhow::Result<ConfigStore> {
    if foxden_api::restore_pending_backup(paths, database).await {
        ConfigStore::open(&paths.config_dir).context("loading the restored configuration")
    } else {
        Ok(config)
    }
}

/// Raises the open-files limit to the hard limit and logs it: a warning
/// when it stays below twice the connections served at once, as every
/// connection takes a descriptor and media files, ffmpeg and the
/// database need theirs (`LimitNOFILE` in the unit file).
fn raise_open_files_limit() {
    let wanted = u64::try_from(2 * foxden_server::MAX_CONNECTIONS).unwrap_or(u64::MAX);
    match foxden_os::open_files::raise_limit() {
        Ok(limit) if limit.soft.is_some_and(|soft| soft < wanted) => tracing::warn!(
            soft = ?limit.soft,
            hard = ?limit.hard,
            wanted,
            "the open-files limit is low; raise LimitNOFILE (docs/deployment.md)"
        ),
        Ok(limit) => tracing::info!(soft = ?limit.soft, hard = ?limit.hard, "open-files limit"),
        Err(error) => tracing::warn!(%error, "cannot raise the open-files limit"),
    }
}

/// The logger prunes old files itself unless the log archive takes them.
fn log_pruning(config: &ConfigStore) -> LogPruning {
    if config.extensions().log_archive {
        LogPruning::Never
    } else {
        let days = config.server().log_file_retention_days;
        LogPruning::KeepFiles(usize::try_from(days).unwrap_or(1))
    }
}

/// Runs the server until it stops; returns whether a restart was asked for
/// (`/System/Restart`). Logs, listeners and the database are closed when it
/// returns. `anv_debug` is the `ANV_DEBUG` value `IntelVulkanVideo` set.
async fn run(
    options: StartupOptions,
    paths: ServerPaths,
    lock: LockOutcome,
    config: ConfigStore,
    anv_debug: Option<String>,
) -> anyhow::Result<bool> {
    let _log_guard = logging::init(&paths.log_dir, log_pruning(&config))?;
    tracing::info!(?paths, "starting");
    if let Some(value) = anv_debug {
        tracing::info!("IntelVulkanVideo is on: ANV_DEBUG={value}");
    }
    server_lock::report(lock);
    raise_open_files_limit();
    trickplay_storage::report_unused_setting(&config, &paths);
    if config.network().enable_https {
        tracing::warn!(
            "EnableHttps is set but this server does not do TLS; put a reverse proxy in front (docs/deployment.md)"
        );
    }

    let database = Database::connect(&options.database_url, options.pool_options())
        .await
        .context("connecting to PostgreSQL and migrating")?;
    tracing::info!("database ready");
    let config = reopen_after_restore(&paths, &database, config).await?;
    // After a restore, which may bring back an older server's files.
    foxden_api::move_old_splashscreen_upload(&paths, &config);

    let port =
        u16::try_from(config.network().internal_http_port).context("HTTP port out of range")?;
    let bind = options
        .bind
        .unwrap_or_else(|| SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)));
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(%bind, "listening");
    let listen_port = listener.local_addr().context("the bound address")?.port();
    #[cfg(unix)]
    let unix_socket = bind_unix_socket(&options, &paths)?;
    let mut supervisor = TaskSupervisor::new();
    let shutdown = supervisor.shutdown_token();
    spawn_signal_watch(&mut supervisor);
    let state = app_state(
        &options,
        &paths,
        config,
        database.clone(),
        shutdown.clone(),
        listen_port,
    )?;
    state.empty_transcode_folder().await;
    spawn_library_scans(&mut supervisor, &state);
    spawn_trickplay_move(&mut supervisor, &state);
    spawn_server_notifications(&mut supervisor, &state);
    spawn_heap_trim(&mut supervisor);

    let environment = Arc::clone(&state.environment);
    let app = foxden_server::app(state, &paths.web_dir);
    #[cfg(unix)]
    let (unix_listener, _socket_file) = unix_socket.unzip();
    // The listeners are bound: connections wait in their queues.
    spawn_systemd_notifications(&mut supervisor);
    foxden_server::serve(
        app,
        listener,
        #[cfg(unix)]
        unix_listener,
        &shutdown,
        SHUTDOWN_GRACE,
    )
    .await?;

    supervisor.shutdown(SHUTDOWN_GRACE).await;
    database.close().await;
    let restart = environment.restart_requested();
    tracing::info!(restart, "stopped");
    Ok(restart)
}

/// Starts the server again in place: the same executable, arguments and
/// environment (Jellyfin restarts its host in-process).
fn restart_process() -> anyhow::Result<()> {
    let executable = std::env::current_exe().context("finding the server executable")?;
    let mut command = std::process::Command::new(executable);
    command.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        let error = command.exec();
        Err(error).context("restarting the server")
    }
    #[cfg(not(unix))]
    {
        command.spawn().context("restarting the server")?;
        Ok(())
    }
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

/// The shared request state: configuration, database, server id (in
/// Jellyfin's `DataPath`) and startup environment.
fn app_state(
    options: &StartupOptions,
    paths: &ServerPaths,
    config: ConfigStore,
    database: Database,
    shutdown: CancellationToken,
    listen_port: u16,
) -> anyhow::Result<AppState> {
    let identity = ServerIdentity::load_or_create(&paths.internal_data_dir())
        .context("loading the server id")?;
    let mut environment = ServerEnvironment::new(paths.clone(), shutdown);
    environment.published_server_url = options.published_server_url();
    environment.package_name.clone_from(&options.package_name);
    environment.listen_port = Some(listen_port);
    let mut state = AppState::new(
        Arc::new(config),
        database,
        Arc::new(identity),
        Arc::new(environment),
    );
    // Runs `ffmpeg -version` once, before the server takes requests.
    state.find_ffmpeg(options.ffmpeg.as_deref());
    state.probe_gpu();
    Ok(state)
}

/// Tells systemd (a `Type=notify` unit) the server is ready, keeps its
/// watchdog fed from the main runtime (a stuck runtime stops the
/// pings, and systemd restarts the server), and says when a stop
/// begins. Nothing without `NOTIFY_SOCKET`.
fn spawn_systemd_notifications(supervisor: &mut TaskSupervisor) {
    let Some(notifier) = SystemdNotifier::from_environment() else {
        return;
    };
    if let Err(error) = notifier.send(Notice::Ready) {
        tracing::warn!(%error, "cannot tell systemd the server is ready");
    }
    let interval = foxden_os::watchdog_interval();
    supervisor.spawn("systemd-notifications", |token| async move {
        loop {
            // Twice per interval, as systemd advises.
            let ping = async {
                match interval {
                    Some(interval) => tokio::time::sleep(interval / 2).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = ping => {
                    if let Err(error) = notifier.send(Notice::Watchdog) {
                        tracing::warn!(%error, "cannot reach systemd's watchdog");
                    }
                }
                () = token.cancelled() => {
                    if let Err(error) = notifier.send(Notice::Stopping) {
                        tracing::debug!(%error, "cannot tell systemd of the stop");
                    }
                    return Ok(());
                }
            }
        }
    });
}

/// How often the free heap is looked at (ADR 0084).
const HEAP_SAMPLE: Duration = Duration::from_secs(15);

/// Hands memory freed after heavy work (scans, pictures, large lists)
/// back to the system: glibc's malloc keeps it otherwise (ADR 0084).
/// Without glibc the task ends at once.
fn spawn_heap_trim(supervisor: &mut TaskSupervisor) {
    supervisor.spawn("heap-trim", |token| async move {
        let mut trimmer = HeapTrimmer::new();
        loop {
            tokio::select! {
                () = tokio::time::sleep(HEAP_SAMPLE) => {}
                () = token.cancelled() => return Ok(()),
            }
            let Some(free) = foxden_os::heap_trim::free_heap_bytes() else {
                return Ok(());
            };
            if !trimmer.should_trim(free) {
                continue;
            }
            let report = tokio::task::spawn_blocking(foxden_os::heap_trim::trim_free_heap)
                .await
                .context("the heap trim stopped")?;
            trimmer.trimmed(foxden_os::heap_trim::free_heap_bytes().unwrap_or(free));
            tracing::debug!(
                free_mib = free / (1024 * 1024),
                resident_before_mib = report.resident_before.map(|bytes| bytes / (1024 * 1024)),
                resident_after_mib = report.resident_after.map(|bytes| bytes / (1024 * 1024)),
                "returned freed heap memory to the system"
            );
        }
    });
}

/// Moves the trickplay sets to a newly configured folder (ADR 0071), at
/// background priority; nothing when no move is due.
fn spawn_trickplay_move(supervisor: &mut TaskSupervisor, state: &AppState) {
    if state.environment.paths.trickplay.previous().is_none() {
        return;
    }
    let state = state.clone();
    supervisor.spawn("trickplay-move", |token| async move {
        foxden_os::background::spawn(async move {
            trickplay_storage::move_sets(&state, &token).await;
        })
        .await
        .context("the trickplay move stopped")?;
        Ok(())
    });
}

/// Runs library scans on request (the "Scan Media Library" task asks on
/// its schedule) and the real-time monitor that requests them.
fn spawn_library_scans(supervisor: &mut TaskSupervisor, state: &AppState) {
    let scans = Arc::clone(&state.scans);
    supervisor.spawn("library-scans", |token| async move {
        // At background priority, with the background database pool.
        foxden_os::background::spawn(async move { scans.run(None, token).await })
            .await
            .context("the library scans stopped")?;
        Ok(())
    });
    let config = Arc::clone(&state.config);
    let settings = MonitorSettings {
        delay: Arc::new(move || {
            let seconds = config.server().library_monitor_delay;
            Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
        }),
        refresh: Duration::from_secs(60),
    };
    let database = state.database.clone();
    let scans = Arc::clone(&state.scans);
    supervisor.spawn("library-monitor", |token| async move {
        foxden_library::scan::run_library_monitor(database, scans, settings, token).await;
        Ok(())
    });
}

/// Sends the server's own WebSocket messages (changes, progress, stop),
/// stops idle or long-paused playback and answers client discovery.
fn spawn_server_notifications(supervisor: &mut TaskSupervisor, state: &AppState) {
    let notifying = state.clone();
    supervisor.spawn("server-notifications", |token| async move {
        Box::pin(foxden_api::run_server_notifications(notifying, token)).await;
        Ok(())
    });
    let scheduling = state.clone();
    supervisor.spawn("scheduled-tasks", |token| async move {
        foxden_api::run_scheduled_tasks(scheduling, token).await;
        Ok(())
    });
    let posting = state.clone();
    supervisor.spawn("webhooks", |token| async move {
        foxden_api::run_webhooks(posting, token).await;
        Ok(())
    });
    let checking = state.clone();
    supervisor.spawn("playback-checks", |token| async move {
        Box::pin(foxden_api::run_playback_checks(checking, token)).await;
        Ok(())
    });
    let syncing = state.clone();
    supervisor.spawn("sync-play", |token| async move {
        foxden_api::run_sync_play(syncing, token).await;
        Ok(())
    });
    let discovering = state.clone();
    supervisor.spawn("auto-discovery", |token| async move {
        foxden_api::run_auto_discovery(discovering, token).await;
        Ok(())
    });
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
