//! The server's `ProcessLock` (Phase 29): before any thread starts, the
//! process may write only below its own folders and start only system
//! programs, ffmpeg and itself. The server's own code never writes,
//! moves or deletes media, lock or no lock (ADR 0070); the lock is the
//! defence in depth that keeps them read-only whatever happens inside it
//! (a bug, an exploited parser).

use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use foxden_api::ConfigStore;
use foxden_core::ServerPaths;
use foxden_os::LockOutcome;
use foxden_os::ProcessLock;

use crate::startup_options::StartupOptions;

/// The exit status that asks systemd for a fresh start
/// (`RestartForceExitStatus=`): an `exec` would keep the lock, so folders
/// configured since the start would stay read-only.
pub const RESTART_EXIT_STATUS: i32 = 75;

/// Locks the process for `options` (call before any thread starts).
///
/// # Errors
/// The server's folders cannot be created or the configuration read.
pub fn lock(options: &StartupOptions, paths: &ServerPaths) -> anyhow::Result<LockOutcome> {
    paths.create_dirs().context("creating server folders")?;
    let config = ConfigStore::open(&paths.config_dir).context("loading configuration")?;
    let mut lock = ProcessLock::new()
        .write(&paths.data_dir)
        .write(&paths.config_dir)
        .write(&paths.cache_dir)
        .write(&paths.log_dir)
        .write(paths.trickplay.root());
    if let Some(previous) = paths.trickplay.previous() {
        // Until the sets have moved out (ADR 0071).
        lock = lock.write(previous);
    }
    let encoding = config.encoding().ok();
    if let Some(folder) = encoding
        .as_ref()
        .and_then(|options| options.transcoding_temp_path.as_deref())
        .filter(|path| !path.trim().is_empty())
    {
        lock = lock.write(Path::new(folder));
    }
    // Not `MetadataPath`: metadata always goes to `<data>/metadata`
    // (`ServerPaths::metadata_dir`), and the setting naming a media
    // folder would make that folder writable.
    #[cfg(unix)]
    if let Some(settings) = options.unix_socket()?
        && let Some(folder) = settings.socket_path(&paths.config_dir).parent()
    {
        lock = lock.write(folder);
    }
    let configured = encoding.and_then(|options| options.encoder_app_path);
    for ffmpeg in [options.ffmpeg.clone(), configured]
        .into_iter()
        .flatten()
        .filter(|path| !path.trim().is_empty())
    {
        lock = lock.programs_beside(Path::new(&ffmpeg));
    }
    if let Some(found) = on_path("ffmpeg") {
        lock = lock.programs_beside(&found);
    }
    if let Ok(server) = std::env::current_exe() {
        lock = lock.programs_beside(&server);
    }
    Ok(lock.apply())
}

/// Logs what `lock` did (logging starts after it).
pub fn report(outcome: LockOutcome) {
    match outcome {
        LockOutcome::Locked => tracing::info!(
            "the process is locked (Landlock): it writes only to its own folders, a second guard over the media"
        ),
        LockOutcome::Unsupported => {
            tracing::warn!(
                "this kernel has no Landlock: the process is not locked; the server still never writes to the media, but without the second guard"
            );
        }
        LockOutcome::Off => tracing::warn!(
            "FOXDEN_SANDBOX=off: the process is not locked; the server still never writes to the media, but without the second guard"
        ),
        LockOutcome::Failed(error) => tracing::warn!(
            %error,
            "Landlock refused the lock: the process is not locked; the server still never writes to the media, but without the second guard"
        ),
    }
}

/// `name` in a `$PATH` folder.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|candidate| candidate.is_file())
}
