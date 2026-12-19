//! `TaskWorker`: one scheduled task's state (Jellyfin's
//! `ScheduledTaskWorker`): whether it runs and how far, its triggers
//! (`<config>/ScheduledTasks/<id>.js`, the task's defaults until saved)
//! and its last result (`<data>/ScheduledTasks/<id>.js`).

use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use foxden_model::generated::enums::TaskState;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_model::generated::objects::TaskInfo;
use foxden_model::generated::objects::TaskResult;
use foxden_model::generated::objects::TaskTriggerInfo;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;

use crate::tasks::scheduled_task::ScheduledTask;

/// A run in progress.
#[derive(Debug)]
struct Running {
    cancel: CancellationToken,
    progress: Option<f64>,
}

#[derive(Debug, Default)]
struct WorkerState {
    running: Option<Running>,
    last_result: Option<TaskResult>,
    triggers: Vec<TaskTriggerInfo>,
    timers: Vec<AbortHandle>,
}

/// A scheduled task and its state.
pub struct TaskWorker {
    task: Box<dyn ScheduledTask>,
    id: String,
    triggers_file: PathBuf,
    history_file: PathBuf,
    state: Mutex<WorkerState>,
}

impl std::fmt::Debug for TaskWorker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TaskWorker")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl TaskWorker {
    /// `task` with its saved triggers and last result.
    #[must_use]
    pub fn new(task: Box<dyn ScheduledTask>, config_dir: &Path, data_dir: &Path) -> Self {
        let id = foxden_core::md5_guid(task.type_name());
        let file = format!("{}.js", id.hyphenated());
        let triggers_file = config_dir.join("ScheduledTasks").join(&file);
        let history_file = data_dir.join("ScheduledTasks").join(&file);
        let triggers = read_json(&triggers_file).unwrap_or_else(|| task.default_triggers());
        let last_result = read_json(&history_file);
        Self {
            task,
            id: id.simple().to_string(),
            triggers_file,
            history_file,
            state: Mutex::new(WorkerState {
                triggers,
                last_result,
                ..WorkerState::default()
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, WorkerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `Id`: the MD5 of the task's type name (`N`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn task(&self) -> &dyn ScheduledTask {
        self.task.as_ref()
    }

    /// `State`.
    #[must_use]
    pub fn state(&self) -> TaskState {
        match &self.lock().running {
            Some(running) if running.cancel.is_cancelled() => TaskState::Cancelling,
            Some(_) => TaskState::Running,
            None => TaskState::Idle,
        }
    }

    /// `LastExecutionResult`.
    #[must_use]
    pub fn last_result(&self) -> Option<TaskResult> {
        self.lock().last_result.clone()
    }

    /// `Triggers`.
    #[must_use]
    pub fn triggers(&self) -> Vec<TaskTriggerInfo> {
        self.lock().triggers.clone()
    }

    /// `ScheduledTaskHelpers.GetTaskInfo`, names in the server's culture.
    #[must_use]
    pub fn info(&self, config: &ServerConfiguration) -> TaskInfo {
        let culture = config.ui_culture.as_str();
        let text = |phrase| foxden_core::localization::localized_string(phrase, culture);
        let state = self.lock();
        let task_state = match &state.running {
            Some(running) if running.cancel.is_cancelled() => TaskState::Cancelling,
            Some(_) => TaskState::Running,
            None => TaskState::Idle,
        };
        TaskInfo {
            category: Some(text(self.task.category_phrase())),
            current_progress_percentage: state
                .running
                .as_ref()
                .and_then(|running| running.progress),
            description: Some(self.task.description(config)),
            id: Some(self.id.clone()),
            is_hidden: self.task.is_hidden(),
            key: Some(self.task.key().to_owned()),
            last_execution_result: state.last_result.clone(),
            name: Some(text(self.task.name_phrase())),
            state: task_state,
            triggers: Some(state.triggers.clone()),
        }
    }

    /// Saves and keeps `triggers` (the caller restarts the timers).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn set_triggers(&self, triggers: Vec<TaskTriggerInfo>) -> std::io::Result<()> {
        write_json(&self.triggers_file, &triggers)?;
        self.lock().triggers = triggers;
        Ok(())
    }

    /// `Cancel`: false when it does not run.
    pub fn cancel(&self) -> bool {
        match &self.lock().running {
            Some(running) => {
                running.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Marks a run as begun; none when one runs already.
    pub(crate) fn begin(&self) -> Option<CancellationToken> {
        let mut state = self.lock();
        if state.running.is_some() {
            return None;
        }
        let cancel = CancellationToken::new();
        state.running = Some(Running {
            cancel: cancel.clone(),
            progress: None,
        });
        Some(cancel)
    }

    /// `OnProgressChanged`: at most 100.
    pub(crate) fn report(&self, progress: f64) {
        if let Some(running) = &mut self.lock().running {
            running.progress = Some(progress.min(100.0));
        }
    }

    /// The run ended with `result`, which is saved.
    pub(crate) fn finish(&self, result: TaskResult) {
        if let Err(error) = write_json(&self.history_file, &result) {
            tracing::error!(%error, task = %self.id, "cannot save the task's result");
        }
        let mut state = self.lock();
        state.running = None;
        state.last_result = Some(result);
    }

    /// Replaces the trigger timers, stopping the old ones.
    pub(crate) fn replace_timers(&self, timers: Vec<AbortHandle>) {
        let old = std::mem::replace(&mut self.lock().timers, timers);
        for timer in old {
            timer.abort();
        }
    }
}

/// A JSON file's value; none when missing or unreadable (logged).
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok().filter(|bytes| !bytes.is_empty())?;
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::error!(%error, path = %path.display(), "Error deserializing");
            None
        }
    }
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn task_ids_are_jellyfins() {
        let id = foxden_core::md5_guid(
            "Emby.Server.Implementations.ScheduledTasks.Tasks.RefreshMediaLibraryTask",
        );
        // The id jellyfin-web links "Scan Media Library" by.
        assert_eq!(id.simple().to_string(), "7738148ffcd07979c7ceb148e06b3aed");
    }
}
