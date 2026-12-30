//! `TrickplayImagesTask`: Jellyfin's "Generate Trickplay Images"
//! (`MediaBrowser.Providers/Trickplay/TrickplayImagesTask.cs`), daily at
//! 3:00: every video's sets brought up to date (`trickplay_refresh`),
//! made only in libraries with trickplay extraction on. The libraries are
//! read once; the videos in libraries with it off are not visited one by
//! one: what sets they still have are cleared at once
//! (`trickplay_refresh::clear_sets`).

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

    fn is_configurable(&self) -> bool {
        false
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
            let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
            let database = &context.state.database;
            let all = database.trickplay().videos().await.map_err(failed)?;
            let libraries = database.libraries().all().await.map_err(failed)?;
            let mut videos = Vec::new();
            let mut turned_off = Vec::new();
            for video in &all {
                match trickplay_refresh::library_of(&libraries, video) {
                    Some(library) if library.options.enable_trickplay_image_extraction => {
                        videos.push(video);
                    }
                    Some(_) => turned_off.push(video.id),
                    // In no library: nothing to make or clear.
                    None => {}
                }
            }
            if let Err(error) =
                trickplay_refresh::clear_sets(context.state, &turned_off, &libraries).await
            {
                tracing::error!(%error, "Error clearing trickplay files");
            }
            for (done, video) in videos.iter().enumerate() {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                let refreshed = tokio::select! {
                    () = context.cancel.cancelled() => return Err(TaskFailure::Cancelled),
                    refreshed = trickplay_refresh::refresh_in(context.state, video, RefreshMode::Missing, &libraries) => refreshed,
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
