//! `RustpipedSyncTask` (ours, ADR 0010): "Sync rustpiped subscriptions",
//! every 15 minutes: each linked user's channels and new videos into
//! their Subscriptions library (`rustpiped_sync`).

use jf_model::generated::enums::TaskTriggerInfoType;
use jf_model::generated::objects::TaskTriggerInfo;

use crate::rustpiped_sync;
use crate::scheduled_task::ScheduledTask;
use crate::scheduled_task::TaskContext;
use crate::scheduled_task::TaskFailure;
use crate::scheduled_task::TaskRun;

/// Ticks (100 ns) in 15 minutes.
const INTERVAL_TICKS: i64 = 15 * 60 * 10_000_000;

/// The rustpiped sync task.
#[derive(Debug, Default)]
pub struct RustpipedSyncTask;

impl ScheduledTask for RustpipedSyncTask {
    fn type_name(&self) -> &'static str {
        "JellyfinRs.Rustpiped.RustpipedSyncTask"
    }

    fn key(&self) -> &'static str {
        "RustpipedSync"
    }

    // Our own task: no translations, so the phrases are the English text.
    fn name_phrase(&self) -> &'static str {
        "Sync rustpiped subscriptions"
    }

    fn description_phrase(&self) -> &'static str {
        "Brings the channels and new videos of each user's rustpiped account into their Subscriptions library."
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(INTERVAL_TICKS),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let run = rustpiped_sync::sync_all(context.state, context.cancel, context.progress)
                .await
                .map_err(|error| TaskFailure::Failed(error.to_string()))?;
            // A key rustpiped refuses is its user's to replace, not a
            // failure of the task.
            if run.failed > 0 {
                return Err(TaskFailure::Failed(format!(
                    "{} linked users could not be synced; see the log",
                    run.failed
                )));
            }
            Ok(())
        })
    }
}
