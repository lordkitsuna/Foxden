//! Logging to stdout and to daily files in the log folder.

use std::path::Path;

use anyhow::Context;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::RollingFileAppender;
use tracing_appender::rolling::Rotation;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Starts logging; `RUST_LOG` filters (default `info`). Log files are
/// `log.YYYY-MM-DD.log`, keeping `retention_days` of them. Keep the guard
/// alive until shutdown so buffered lines reach the file.
///
/// # Errors
/// The log folder cannot be used or logging is already set up.
pub fn init(log_dir: &Path, retention_days: usize) -> anyhow::Result<WorkerGuard> {
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("log")
        .filename_suffix("log")
        .max_log_files(retention_days.max(1))
        .build(log_dir)
        .with_context(|| format!("log files in {}", log_dir.display()))?;
    let (file_writer, guard) = tracing_appender::non_blocking(appender);
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter()))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file_writer)
                .with_filter(filter()),
        )
        .try_init()
        .context("starting logging")?;
    Ok(guard)
}
