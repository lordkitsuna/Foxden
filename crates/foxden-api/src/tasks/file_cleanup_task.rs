//! `FileCleanupTask`: Jellyfin's `DeleteTranscodeFileTask` ("Clean
//! Transcode Directory": files older than a day, at startup and daily),
//! `DeleteCacheFileTask` ("Clean Cache Directory": cache files older than
//! 30 days, daily; not Jellyfin's `<temp>/jellyfin`, which Foxden never
//! writes and any local user could plant links in) and
//! `DeleteLogFileTask` ("Clean Log Directory": logs older than
//! `LogFileRetentionDays`, daily, leaving the logger's own files). Files
//! that cannot be deleted are logged and skipped; the transcode and cache
//! cleanups then remove empty folders below their root. With the
//! `LogArchive` extension, old logs are compressed into the log archive
//! instead, the logger's files too (the logger then keeps them all).

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use foxden_core::ServerPaths;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_model::generated::objects::TaskTriggerInfo;
use foxden_os::background;
use tokio_util::sync::CancellationToken;

use crate::dto::task_trigger_dto;
use crate::system::log_archive;
use crate::system::log_archive::LogArchive;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Which folder the task cleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCleanupTask {
    Transcode,
    Cache,
    Logs,
}

/// One folder to clean: files modified before the cutoff go.
struct Sweep {
    folder: PathBuf,
    older_than: Duration,
    /// Remove empty folders afterwards.
    prune: bool,
    old_files: OldFiles,
}

/// What happens to the files past the age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OldFiles {
    Delete,
    /// Delete, but keep the logger's own files (`log_*`, ours `log.*`),
    /// which the logger prunes itself.
    DeleteExceptLoggerFiles,
    /// Compress the logs directly in the folder into its log archive,
    /// trimmed to `max_bytes` if given; delete the rest.
    ArchiveLogs {
        max_bytes: Option<u64>,
    },
}

impl FileCleanupTask {
    /// The folders a run cleans, from the server's settings.
    fn sweeps(self, context: &TaskContext<'_>) -> Vec<Sweep> {
        let paths = &context.state.environment.paths;
        match self {
            Self::Transcode => vec![Sweep {
                folder: context.state.transcode_folder(),
                older_than: DAY,
                prune: true,
                old_files: OldFiles::Delete,
            }],
            Self::Cache => cache_sweeps(paths),
            Self::Logs => {
                let days = u32::try_from(context.state.config.server().log_file_retention_days)
                    .unwrap_or(0);
                let extensions = context.state.config.extensions();
                let (old_files, days) = if extensions.log_archive {
                    let megabytes = extensions.log_archive_max_megabytes;
                    let max_bytes = (megabytes > 0).then(|| megabytes.saturating_mul(1024 * 1024));
                    // Never today's file, which the logger still writes.
                    (OldFiles::ArchiveLogs { max_bytes }, days.max(1))
                } else {
                    (OldFiles::DeleteExceptLoggerFiles, days)
                };
                vec![Sweep {
                    folder: paths.log_dir.clone(),
                    older_than: DAY * days,
                    prune: false,
                    old_files,
                }]
            }
        }
    }
}

/// The cache cleanup's sweeps: only the server's own cache folder. The
/// shared temporary folder is left alone (audit 2026-12-25): nothing here
/// writes `<temp>/jellyfin`, and a local user who creates it, or a link by
/// that name, would have the server delete files for them.
fn cache_sweeps(paths: &ServerPaths) -> Vec<Sweep> {
    vec![Sweep {
        folder: paths.cache_dir.clone(),
        older_than: DAY * 30,
        prune: true,
        old_files: OldFiles::Delete,
    }]
}

impl ScheduledTask for FileCleanupTask {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Transcode => {
                "Emby.Server.Implementations.ScheduledTasks.Tasks.DeleteTranscodeFileTask"
            }
            Self::Cache => "Emby.Server.Implementations.ScheduledTasks.Tasks.DeleteCacheFileTask",
            Self::Logs => "Emby.Server.Implementations.ScheduledTasks.Tasks.DeleteLogFileTask",
        }
    }

    fn key(&self) -> &'static str {
        match self {
            Self::Transcode => "DeleteTranscodeFiles",
            Self::Cache => "DeleteCacheFiles",
            Self::Logs => "CleanLogFiles",
        }
    }

    fn name_phrase(&self) -> &'static str {
        match self {
            Self::Transcode => "TaskCleanTranscode",
            Self::Cache => "TaskCleanCache",
            Self::Logs => "TaskCleanLogs",
        }
    }

    fn description_phrase(&self) -> &'static str {
        match self {
            Self::Transcode => "TaskCleanTranscodeDescription",
            Self::Cache => "TaskCleanCacheDescription",
            Self::Logs => "TaskCleanLogsDescription",
        }
    }

    fn description(&self, config: &ServerConfiguration) -> String {
        let text = foxden_core::localization::localized_string(
            self.description_phrase(),
            &config.ui_culture,
        );
        text.replace("{0}", &config.log_file_retention_days.to_string())
    }

    fn category_phrase(&self) -> &'static str {
        "TasksMaintenanceCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        let daily = TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(task_trigger_dto::time_of_day_ticks(24)),
            ..TaskTriggerInfo::default()
        };
        if *self == Self::Transcode {
            let startup = TaskTriggerInfo {
                r#type: TaskTriggerInfoType::StartupTrigger,
                ..TaskTriggerInfo::default()
            };
            vec![startup, daily]
        } else {
            vec![daily]
        }
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let sweeps = self.sweeps(&context);
            let count = f64::from(u32::try_from(sweeps.len()).unwrap_or(1));
            for (index, sweep) in sweeps.into_iter().enumerate() {
                let done = f64::from(u32::try_from(index).unwrap_or(0));
                let cancel = context.cancel.clone();
                let progress = context.progress;
                let report = move |share: f64| progress((done + share / 100.0) / count * 100.0);
                let swept = background::spawn_blocking(move || sweep.run(&cancel));
                let outcome = swept
                    .await
                    .map_err(|error| TaskFailure::Failed(error.to_string()))?;
                outcome?;
                report(100.0);
            }
            (context.progress)(100.0);
            Ok(())
        })
    }
}

impl Sweep {
    /// Deletes or archives the old files (none when the folder is
    /// missing), then removes the empty folders when asked.
    fn run(&self, cancel: &CancellationToken) -> Result<(), TaskFailure> {
        let Some(cutoff) = SystemTime::now().checked_sub(self.older_than) else {
            return Ok(());
        };
        let mut files = Vec::new();
        collect_files(&self.folder, &mut files);
        let mut old: Vec<(SystemTime, PathBuf)> = Vec::new();
        for file in files {
            let modified = std::fs::metadata(&file).and_then(|metadata| metadata.modified());
            if let Ok(modified) = modified
                && modified < cutoff
                && self.handles(&file)
            {
                old.push((modified, file));
            }
        }
        // Oldest first, so the archive keeps the logs in order.
        old.sort();
        let archive = LogArchive::in_folder(&self.folder);
        for (_, file) in old {
            if cancel.is_cancelled() {
                return Err(TaskFailure::Cancelled);
            }
            if matches!(self.old_files, OldFiles::ArchiveLogs { .. }) && self.is_listed_log(&file) {
                if let Err(error) = archive.add(&file) {
                    tracing::error!(%error, file = %file.display(), "Error archiving log file");
                }
            } else if let Err(error) = std::fs::remove_file(&file) {
                tracing::error!(%error, file = %file.display(), "Error deleting file");
            }
        }
        if let OldFiles::ArchiveLogs {
            max_bytes: Some(max_bytes),
        } = self.old_files
        {
            match archive.trim(max_bytes) {
                Ok(0) => {}
                Ok(dropped) => tracing::info!(dropped, "Dropped the oldest archived logs"),
                Err(error) => tracing::error!(%error, "Error trimming the log archive"),
            }
        }
        if self.prune {
            prune_empty(&self.folder);
        }
        Ok(())
    }

    /// Whether this sweep deletes or archives `file` once it is old.
    fn handles(&self, file: &Path) -> bool {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        match self.old_files {
            OldFiles::Delete => true,
            OldFiles::DeleteExceptLoggerFiles => {
                !(name.starts_with("log_") || name.starts_with("log."))
            }
            // The archive (and a rewrite of it) stays however old.
            OldFiles::ArchiveLogs { .. } => {
                !(name.starts_with(log_archive::ARCHIVE_NAME)
                    && file.parent() == Some(&*self.folder))
            }
        }
    }

    /// A `.log` or `.txt` file directly in the folder (what
    /// `/System/Logs` lists).
    fn is_listed_log(&self, file: &Path) -> bool {
        file.parent() == Some(&*self.folder)
            && file
                .extension()
                .is_some_and(|extension| extension == "log" || extension == "txt")
    }
}

/// Every file below `folder` (`GetFiles(directory, true)`).
fn collect_files(folder: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_files(&path, files),
            Ok(kind) if kind.is_file() => files.push(path),
            _ => {}
        }
    }
}

/// `DeleteEmptyFolders`: removes the empty folders below `folder`, deepest
/// first, never `folder` itself.
fn prune_empty(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            prune_empty(&path);
            let empty = std::fs::read_dir(&path).is_ok_and(|mut inside| inside.next().is_none());
            if empty && let Err(error) = std::fs::remove_dir(&path) {
                tracing::error!(%error, folder = %path.display(), "Error deleting directory");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::SystemTime;

    use foxden_core::ServerPaths;
    use tokio_util::sync::CancellationToken;

    use super::OldFiles;
    use super::Sweep;

    fn age(path: &std::path::Path, days: u64) {
        let file = std::fs::File::options()
            .write(true)
            .open(path)
            .expect("open");
        let then = SystemTime::now() - Duration::from_secs(days * 24 * 3600);
        file.set_modified(then).expect("set time");
    }

    #[test]
    fn old_files_and_empty_folders_go() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("job/segments")).expect("folders");
        for name in [
            "old.ts",
            "job/segments/old.ts",
            "new.ts",
            "log_20240101.log",
            "log.2024-01-01.log",
        ] {
            std::fs::write(root.join(name), "x").expect("file");
        }
        for name in [
            "old.ts",
            "job/segments/old.ts",
            "log_20240101.log",
            "log.2024-01-01.log",
        ] {
            age(&root.join(name), 3);
        }
        let sweep = Sweep {
            folder: root.to_path_buf(),
            older_than: Duration::from_secs(24 * 3600),
            prune: true,
            old_files: OldFiles::DeleteExceptLoggerFiles,
        };
        sweep.run(&CancellationToken::new()).expect("swept");
        let mut left: Vec<String> = std::fs::read_dir(root)
            .expect("read")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["log.2024-01-01.log", "log_20240101.log", "new.ts"],
            "old files and the emptied folders went"
        );
    }

    #[test]
    fn the_cache_cleanup_stays_in_the_cache_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        let paths = ServerPaths::new(root, None, None, None, &root.join("web"));
        let folders: Vec<std::path::PathBuf> = super::cache_sweeps(&paths)
            .into_iter()
            .map(|sweep| sweep.folder)
            .collect();
        assert_eq!(
            folders,
            [paths.cache_dir.as_path()],
            "only the cache folder, never the shared temporary folder"
        );
    }

    #[test]
    fn old_logs_go_into_the_archive() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        std::fs::create_dir(root.join("sub")).expect("folder");
        for name in [
            "log.2024-01-01.log",
            "FFmpeg.Transcode-1.txt",
            "core.dump",
            "sub/old.log",
            "log.2024-01-05.log",
        ] {
            std::fs::write(root.join(name), format!("text of {name}")).expect("file");
        }
        age(&root.join("log.2024-01-01.log"), 4);
        for name in ["FFmpeg.Transcode-1.txt", "core.dump", "sub/old.log"] {
            age(&root.join(name), 3);
        }
        let sweep = Sweep {
            folder: root.to_path_buf(),
            older_than: Duration::from_secs(24 * 3600),
            prune: false,
            old_files: OldFiles::ArchiveLogs { max_bytes: None },
        };
        sweep.run(&CancellationToken::new()).expect("swept");
        // However old the archive gets, it stays.
        age(&root.join(crate::system::log_archive::ARCHIVE_NAME), 30);
        sweep.run(&CancellationToken::new()).expect("swept again");
        let mut left: Vec<String> = std::fs::read_dir(root)
            .expect("read")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["archive.log.zst", "log.2024-01-05.log", "sub"],
            "old files archived or deleted"
        );
        let archive = crate::system::log_archive::LogArchive::in_folder(root);
        let entries = archive.entries().expect("lists");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            ["log.2024-01-01.log", "FFmpeg.Transcode-1.txt"],
            "oldest first; other files and subfolders deleted"
        );
        assert_eq!(
            archive.read(&entries[1]).expect("reads"),
            b"text of FFmpeg.Transcode-1.txt"
        );
    }
}
