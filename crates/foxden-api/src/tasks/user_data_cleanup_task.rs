//! `UserDataCleanupTask`: Jellyfin's `CleanupUserDataTask`, deleting the
//! user data (played state, favourites, ...) of media gone for at least 90
//! days. Jellyfin gives it no trigger; this one runs daily, as the data
//! otherwise stays for good.

use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::dto::task_trigger_dto;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// How long data of removed media is kept (Jellyfin's `LimitDays`).
const RETENTION_DAYS: i64 = 90;

/// The user data cleanup task.
#[derive(Debug, Default)]
pub struct UserDataCleanupTask;

impl ScheduledTask for UserDataCleanupTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.CleanupUserDataTask"
    }

    fn is_configurable(&self) -> bool {
        false
    }

    fn key(&self) -> &'static str {
        "CleanupUserDataTask"
    }

    fn name_phrase(&self) -> &'static str {
        "CleanupUserDataTask"
    }

    fn description_phrase(&self) -> &'static str {
        "CleanupUserDataTaskDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksMaintenanceCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(task_trigger_dto::time_of_day_ticks(24)),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let before = Utc::now() - TimeDelta::days(RETENTION_DAYS);
            let removed = context
                .state
                .database
                .user_data()
                .prune_detached(before)
                .await
                .map_err(|error| TaskFailure::Failed(error.to_string()))?;
            tracing::info!(removed, "user data of removed media cleaned");
            Ok(())
        })
    }
}
