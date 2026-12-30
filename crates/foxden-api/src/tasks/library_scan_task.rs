//! `LibraryScanTask`: Jellyfin's `RefreshMediaLibraryTask` ("Scan Media
//! Library", every 12 hours by default): a full scan through the scan
//! coordinator, its progress the share of libraries done. Cancelling
//! stops waiting; the scan itself finishes in the background.

use std::time::Duration;

use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::dto::task_trigger_dto;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// How often the progress is read while a scan runs.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// The library scan task.
#[derive(Debug, Default)]
pub struct LibraryScanTask;

impl ScheduledTask for LibraryScanTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.RefreshMediaLibraryTask"
    }

    fn is_configurable(&self) -> bool {
        false
    }

    fn key(&self) -> &'static str {
        "RefreshLibrary"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskRefreshLibrary"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskRefreshLibraryDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(task_trigger_dto::time_of_day_ticks(12)),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            let scans = &context.state.scans;
            let scan = scans.scan_and_wait();
            tokio::pin!(scan);
            let mut ticks = tokio::time::interval(PROGRESS_INTERVAL);
            loop {
                tokio::select! {
                    () = &mut scan => return Ok(()),
                    () = context.cancel.cancelled() => return Err(TaskFailure::Cancelled),
                    _ = ticks.tick() => {
                        if let Some(share) = scans.scan_progress() {
                            (context.progress)(share);
                        }
                    }
                }
            }
        })
    }
}
