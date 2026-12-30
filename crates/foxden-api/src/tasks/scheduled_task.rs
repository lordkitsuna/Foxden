//! `ScheduledTask`: one of the server's scheduled tasks (Jellyfin's
//! `IScheduledTask` and `IConfigurableScheduledTask`), run by the
//! `TaskManager`.

use std::future::Future;
use std::pin::Pin;

use foxden_model::generated::objects::ServerConfiguration;
use foxden_model::generated::objects::TaskTriggerInfo;
use tokio_util::sync::CancellationToken;

use crate::AppState;

/// How a run ended other than by finishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskFailure {
    /// Its cancellation token fired (`OperationCanceledException`).
    Cancelled,
    /// It failed; the message as the result's `ErrorMessage`.
    Failed(String),
}

/// A run of a task.
pub type TaskRun<'a> = Pin<Box<dyn Future<Output = Result<(), TaskFailure>> + Send + 'a>>;

/// What a run gets.
#[derive(Clone, Copy)]
pub struct TaskContext<'a> {
    pub state: &'a AppState,
    /// Reports the share done, 0 to 100.
    pub progress: &'a (dyn Fn(f64) + Send + Sync),
    pub cancel: &'a CancellationToken,
}

/// A scheduled task.
pub trait ScheduledTask: Send + Sync {
    /// The .NET type's full name in Jellyfin; the task id is its MD5, so
    /// ids match Jellyfin's.
    fn type_name(&self) -> &'static str;

    /// `Key`.
    fn key(&self) -> &'static str;

    /// The localization phrases of `Name`, `Description` and `Category`.
    fn name_phrase(&self) -> &'static str;
    fn description_phrase(&self) -> &'static str;
    fn category_phrase(&self) -> &'static str;

    /// `Description` in the server's culture (some fill in settings).
    fn description(&self, config: &ServerConfiguration) -> String {
        foxden_core::localization::localized_string(self.description_phrase(), &config.ui_culture)
    }

    /// `IsHidden`.
    fn is_hidden(&self) -> bool {
        false
    }

    /// Whether Jellyfin's task is an `IConfigurableScheduledTask`, whose
    /// `IsHidden` and `IsEnabled` the task list filters by; our own
    /// tasks are.
    fn is_configurable(&self) -> bool {
        true
    }

    /// Whether it runs after each full library scan (Jellyfin's
    /// `ILibraryPostScanTask`, which is not a scheduled task there).
    fn runs_after_library_scans(&self) -> bool {
        false
    }

    /// `IsEnabled`: a disabled task's triggers do not run it.
    fn is_enabled(&self) -> bool {
        true
    }

    /// `GetDefaultTriggers`, used until triggers are saved.
    fn default_triggers(&self) -> Vec<TaskTriggerInfo>;

    /// `ExecuteAsync`.
    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a>;
}
