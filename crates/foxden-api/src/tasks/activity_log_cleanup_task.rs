//! `ActivityLogCleanupTask`: Jellyfin's `CleanActivityLogTask` ("Clean
//! Activity Log", no default trigger): entries older than
//! `ActivityLogRetentionDays`; without that setting (or a negative one)
//! the run fails, as in Jellyfin.

use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// The activity log cleanup task.
#[derive(Debug, Default)]
pub struct ActivityLogCleanupTask;

impl ScheduledTask for ActivityLogCleanupTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.CleanActivityLogTask"
    }

    fn key(&self) -> &'static str {
        "CleanActivityLog"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskCleanActivityLog"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskCleanActivityLogDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksMaintenanceCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        Vec::new()
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let days = context.state.config.server().activity_log_retention_days;
            let Some(days) = days.filter(|days| *days >= 0) else {
                let shown = days.map(|days| days.to_string()).unwrap_or_default();
                return Err(TaskFailure::Failed(format!(
                    "Activity Log Retention days must be at least 0. Currently: {shown}"
                )));
            };
            let before = Utc::now() - TimeDelta::days(i64::from(days));
            let removed = context
                .state
                .database
                .activity_log()
                .clean(before)
                .await
                .map_err(|error| TaskFailure::Failed(error.to_string()))?;
            tracing::info!(removed, "activity log cleaned");
            Ok(())
        })
    }
}
