//! `RustpipedSyncTask` (ours, ADR 0010): "Sync rustpiped subscriptions",
//! every 15 minutes: each linked user's channels and new videos into
//! their Subscriptions library (`rustpiped_sync`); and "Check rustpiped
//! live broadcasts", every 2 minutes, which syncs the users whose live
//! broadcasts changed.

use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::rustpiped::rustpiped_sync;
use crate::rustpiped::rustpiped_sync::SyncKind;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// Ticks (100 ns) in a minute.
const MINUTE_TICKS: i64 = 60 * 10_000_000;

/// The rustpiped sync tasks: the full sync every 15 minutes, and the
/// live check every 2 (rustpiped checks for live channels as often).
#[derive(Debug)]
pub struct RustpipedSyncTask {
    kind: SyncKind,
}

impl RustpipedSyncTask {
    /// "Sync rustpiped subscriptions".
    #[must_use]
    pub const fn full() -> Self {
        Self {
            kind: SyncKind::Full,
        }
    }

    /// "Check rustpiped live broadcasts".
    #[must_use]
    pub const fn live() -> Self {
        Self {
            kind: SyncKind::LiveChanges,
        }
    }
}

impl ScheduledTask for RustpipedSyncTask {
    fn type_name(&self) -> &'static str {
        match self.kind {
            SyncKind::Full => "Foxden.Rustpiped.RustpipedSyncTask",
            SyncKind::LiveChanges => "Foxden.Rustpiped.RustpipedLiveTask",
        }
    }

    fn key(&self) -> &'static str {
        match self.kind {
            SyncKind::Full => "RustpipedSync",
            SyncKind::LiveChanges => "RustpipedLive",
        }
    }

    // Our own tasks: no translations, so the phrases are the English text.
    fn name_phrase(&self) -> &'static str {
        match self.kind {
            SyncKind::Full => "Sync rustpiped subscriptions",
            SyncKind::LiveChanges => "Check rustpiped live broadcasts",
        }
    }

    fn description_phrase(&self) -> &'static str {
        match self.kind {
            SyncKind::Full => {
                "Brings the channels and new videos of each user's rustpiped account into their Subscriptions library."
            }
            SyncKind::LiveChanges => {
                "Adds the broadcasts that went live to each user's Subscriptions library, and removes those that ended."
            }
        }
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        let minutes = match self.kind {
            SyncKind::Full => 15,
            SyncKind::LiveChanges => 2,
        };
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(minutes * MINUTE_TICKS),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let run = rustpiped_sync::sync_all(
                context.state,
                self.kind,
                context.cancel,
                context.progress,
            )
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
