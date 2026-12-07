//! `FileCleanupTask`: Jellyfin's `DeleteTranscodeFileTask` ("Clean
//! Transcode Directory": files older than a day, at startup and daily),
//! `DeleteCacheFileTask` ("Clean Cache Directory": cache files older than
//! 30 days and temporary files older than a day, daily) and
//! `DeleteLogFileTask` ("Clean Log Directory": logs older than
//! `LogFileRetentionDays`, daily, leaving the logger's own files). Files
//! that cannot be deleted are logged and skipped; the transcode and cache
//! cleanups then remove empty folders below their root.

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use jf_model::generated::enums::TaskTriggerInfoType;
use jf_model::generated::objects::ServerConfiguration;
use jf_model::generated::objects::TaskTriggerInfo;
use tokio_util::sync::CancellationToken;

use crate::scheduled_task::ScheduledTask;
use crate::scheduled_task::TaskContext;
use crate::scheduled_task::TaskFailure;
use crate::scheduled_task::TaskRun;
use crate::task_trigger;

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
    /// Keep the logger's own files (`log_*`, ours `log.*`).
    keep_logger_files: bool,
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
                keep_logger_files: false,
            }],
            Self::Cache => vec![
                Sweep {
                    folder: paths.cache_dir.clone(),
                    older_than: DAY * 30,
                    prune: true,
                    keep_logger_files: false,
                },
                Sweep {
                    // `TempDirectory`.
                    folder: std::env::temp_dir().join("jellyfin"),
                    older_than: DAY,
                    prune: true,
                    keep_logger_files: false,
                },
            ],
            Self::Logs => {
                let days = context.state.config.server().log_file_retention_days;
                vec![Sweep {
                    folder: paths.log_dir.clone(),
                    older_than: DAY * u32::try_from(days).unwrap_or(0),
                    prune: false,
                    keep_logger_files: true,
                }]
            }
        }
    }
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
        let text =
            jf_core::localization::localized_string(self.description_phrase(), &config.ui_culture);
        text.replace("{0}", &config.log_file_retention_days.to_string())
    }

    fn category_phrase(&self) -> &'static str {
        "TasksMaintenanceCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        let daily = TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(task_trigger::time_of_day_ticks(24)),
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
                let swept = tokio::task::spawn_blocking(move || sweep.run(&cancel));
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
    /// Deletes the old files (none when the folder is missing), then the
    /// empty folders when asked.
    fn run(&self, cancel: &CancellationToken) -> Result<(), TaskFailure> {
        let Some(cutoff) = SystemTime::now().checked_sub(self.older_than) else {
            return Ok(());
        };
        let mut files = Vec::new();
        collect_files(&self.folder, &mut files);
        for file in files {
            if cancel.is_cancelled() {
                return Err(TaskFailure::Cancelled);
            }
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if self.keep_logger_files && (name.starts_with("log_") || name.starts_with("log.")) {
                continue;
            }
            let modified = std::fs::metadata(&file).and_then(|metadata| metadata.modified());
            if modified.is_ok_and(|modified| modified < cutoff)
                && let Err(error) = std::fs::remove_file(&file)
            {
                tracing::error!(%error, file = %file.display(), "Error deleting file");
            }
        }
        if self.prune {
            prune_empty(&self.folder);
        }
        Ok(())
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

    use tokio_util::sync::CancellationToken;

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
            keep_logger_files: true,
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
}
