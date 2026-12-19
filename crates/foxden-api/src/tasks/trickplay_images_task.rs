//! `TrickplayImagesTask`: Jellyfin's "Generate Trickplay Images"
//! (`MediaBrowser.Providers/Trickplay/TrickplayImagesTask.cs`), daily at
//! 3:00: every video's sets brought up to date (`trickplay_refresh`),
//! made only in libraries with trickplay extraction on.

use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::dto::task_trigger_dto;
use crate::images::trickplay_refresh;
use crate::images::trickplay_refresh::RefreshMode;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// The Generate Trickplay Images task.
#[derive(Debug, Default)]
pub struct TrickplayImagesTask;

impl ScheduledTask for TrickplayImagesTask {
    fn type_name(&self) -> &'static str {
        "MediaBrowser.Providers.Trickplay.TrickplayImagesTask"
    }

    fn key(&self) -> &'static str {
        "RefreshTrickplayImages"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskRefreshTrickplayImages"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskRefreshTrickplayImagesDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::DailyTrigger,
            time_of_day_ticks: Some(task_trigger_dto::time_of_day_ticks(3)),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            let videos = context
                .state
                .database
                .trickplay()
                .videos()
                .await
                .map_err(|error| TaskFailure::Failed(error.to_string()))?;
            for (done, video) in videos.iter().enumerate() {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                let refreshed = tokio::select! {
                    () = context.cancel.cancelled() => return Err(TaskFailure::Cancelled),
                    refreshed = trickplay_refresh::refresh(context.state, video, RefreshMode::Missing) => refreshed,
                };
                if let Err(error) = refreshed {
                    tracing::error!(path = %video.path, %error, "Error creating trickplay files");
                }
                #[expect(clippy::cast_precision_loss, reason = "counts of videos")]
                let share = (done + 1) as f64 / videos.len() as f64;
                (context.progress)(100.0 * share);
            }
            (context.progress)(100.0);
            Ok(())
        })
    }
}
