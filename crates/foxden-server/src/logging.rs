//! Logging to stdout and to daily files in the log folder.

use std::io;
use std::io::IsTerminal;
use std::path::Path;

use anyhow::Context;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::RollingFileAppender;
use tracing_appender::rolling::Rotation;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Which old log files the logger deletes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogPruning {
    /// Keeps this many daily files (`LogFileRetentionDays`).
    KeepFiles(usize),
    /// None: the log cleanup task archives them (the `LogArchive`
    /// extension).
    Never,
}

/// The log writers' threads: dropping it writes out the lines still
/// buffered.
#[derive(Debug)]
pub struct LogGuard {
    _console: WorkerGuard,
    _file: WorkerGuard,
}

/// Starts logging; `RUST_LOG` filters (default `info`). Log files are
/// `log.YYYY-MM-DD.log`, pruned as `pruning` says. Both the console (or
/// the journal) and the file are written by threads of their own, so a
/// slow reader of stdout never stalls a request (audit, 2026-12-25).
/// Keep the guard alive until shutdown so buffered lines are written.
///
/// # Errors
/// The log folder cannot be used or logging is already set up.
pub fn init(log_dir: &Path, pruning: LogPruning) -> anyhow::Result<LogGuard> {
    let mut builder = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("log")
        .filename_suffix("log");
    if let LogPruning::KeepFiles(count) = pruning {
        builder = builder.max_log_files(count.max(1));
    }
    let appender = builder
        .build(log_dir)
        .with_context(|| format!("log files in {}", log_dir.display()))?;
    let (file_writer, file_guard) = tracing_appender::non_blocking(appender);
    let (console_writer, console_guard) = tracing_appender::non_blocking(io::stdout());
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Under systemd the journal adds timestamps itself; colour codes only
    // for a terminal (not the journal, not a redirected file).
    let journal = foxden_os::journal_stream::stdout_is_journal();
    let terminal = io::stdout().is_terminal();
    let console = (!journal).then(|| {
        tracing_subscriber::fmt::layer()
            .with_ansi(terminal)
            .with_writer(console_writer.clone())
            .with_filter(filter())
    });
    let journal_console = journal.then(|| {
        tracing_subscriber::fmt::layer()
            .without_time()
            .with_ansi(false)
            .with_writer(console_writer)
            .with_filter(filter())
    });
    tracing_subscriber::registry()
        .with(console)
        .with(journal_console)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file_writer)
                .with_filter(filter()),
        )
        .try_init()
        .context("starting logging")?;
    Ok(LogGuard {
        _console: console_guard,
        _file: file_guard,
    })
}
