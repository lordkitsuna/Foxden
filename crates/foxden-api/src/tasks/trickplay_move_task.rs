//! `TrickplayMoveTask`: Jellyfin's "Migrate Trickplay Image Location"
//! (`MediaBrowser.Providers/Trickplay/TrickplayMoveImagesTask.cs`), run
//! by hand: the sets of every video moved to where its library's
//! `SaveTrickplayWithMedia` says (`trickplay_refresh::move_sets`).

use std::collections::HashMap;

use foxden_core::ItemId;
use foxden_core::TrickplayInfo;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::images::trickplay_refresh;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// The Migrate Trickplay Image Location task.
#[derive(Debug, Default)]
pub struct TrickplayMoveTask;

impl ScheduledTask for TrickplayMoveTask {
    fn type_name(&self) -> &'static str {
        "MediaBrowser.Providers.Trickplay.TrickplayMoveImagesTask"
    }

    fn key(&self) -> &'static str {
        "MoveTrickplayImages"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskMoveTrickplayImages"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskMoveTrickplayImagesDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksMaintenanceCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        Vec::new()
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
            let repository = context.state.database.trickplay();
            let videos = repository.videos().await.map_err(failed)?;
            let ids: Vec<ItemId> = videos.iter().map(|video| video.id).collect();
            let mut sets: HashMap<ItemId, Vec<TrickplayInfo>> = HashMap::new();
            for info in repository.of_items(&ids).await.map_err(failed)? {
                sets.entry(info.item_id).or_default().push(info);
            }
            for (done, video) in videos.iter().enumerate() {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                if let Some(sets) = sets.get(&video.id) {
                    let moved = trickplay_refresh::move_sets(context.state, video, sets).await;
                    if let Err(error) = moved {
                        tracing::error!(path = %video.path, %error, "Error moving trickplay files");
                    }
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
