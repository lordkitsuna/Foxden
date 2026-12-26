//! `LibraryScanTask`: one library's scan, run as its own task by the
//! `ScanCoordinator`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use foxden_core::Library;
use foxden_db::Database;

use crate::IoPermits;
use crate::build::RefreshScope;
use crate::scan;
use crate::scan::ScanProgress;
use crate::scan::ScanReport;
use crate::scan::scan_config::ScanConfig;
use crate::scan::scan_coordinator;
use crate::scan::scan_coordinator::Progress;

/// One library's scan, run as its own task.
pub(crate) struct LibraryScanTask {
    pub(crate) database: Database,
    pub(crate) config: Arc<ScanConfig>,
    pub(crate) library: Library,
    pub(crate) refreshes: Arc<[RefreshScope]>,
    /// The top-level folders the scan is limited to (none: the whole
    /// library).
    pub(crate) folders: Option<Vec<PathBuf>>,
    pub(crate) permits: IoPermits,
    pub(crate) progress: Arc<Mutex<Progress>>,
}

impl LibraryScanTask {
    /// Scans the library; whether anything in it changed (or the scan
    /// failed part way).
    pub(crate) async fn run(self) -> bool {
        let id = self.library.id;
        {
            let mut progress = scan_coordinator::lock_progress(&self.progress);
            progress.queued.remove(&id);
            progress.active.insert(id, 0.0);
        }
        let tell = |step: ScanProgress| {
            if let Some(hook) = &self.config.progress_hook {
                hook.run(step);
            }
        };
        tell(ScanProgress::Started { library: id });
        let mut settings = self.config.settings(&self.permits);
        settings.refresh = &self.refreshes;
        settings.folders = self.folders.as_deref();
        let report = |share: f64| {
            scan_coordinator::lock_progress(&self.progress)
                .active
                .insert(id, share);
            tell(ScanProgress::Advanced {
                library: id,
                percent: share,
            });
        };
        let started = Instant::now();
        let result = scan::scan_library(&self.database, &self.library, &settings, &report).await;
        let elapsed = started.elapsed();
        {
            let mut progress = scan_coordinator::lock_progress(&self.progress);
            progress.active.remove(&id);
            progress.finished += 1;
        }
        tell(ScanProgress::Completed { library: id });
        let name = &self.library.name;
        match result {
            Ok(done) => {
                log_library_scan(name, &done, elapsed);
                if let Some(hook) = &self.config.change_hook
                    && !done.changes.is_empty()
                {
                    hook.run(&done.changes);
                }
                done.rows_written > 0 || done.removed > 0 || !done.changes.is_empty()
            }
            Err(error) => {
                tracing::error!(
                    library = %name,
                    %error,
                    seconds = elapsed.as_secs_f64(),
                    "library scan failed"
                );
                true
            }
        }
    }
}

/// One line per library scan: what it found and how fast.
fn log_library_scan(name: &str, done: &ScanReport, elapsed: Duration) {
    let seconds = elapsed.as_secs_f64();
    let files = f64::from(u32::try_from(done.files).unwrap_or(u32::MAX));
    let rate = if seconds > 0.0 {
        files / seconds
    } else {
        files
    };
    tracing::info!(
        library = %name,
        files = done.files,
        probed = done.probed,
        items = done.items,
        rows_written = done.rows_written,
        removed = done.removed,
        seconds = format_args!("{seconds:.2}"),
        files_per_second = format_args!("{rate:.0}"),
        "Scanned library {name}: {} files ({} probed) in {seconds:.2} s",
        done.files,
        done.probed,
    );
}
