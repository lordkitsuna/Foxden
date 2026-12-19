//! `ChapterImagesTask`: Jellyfin's "Extract Chapter Images"
//! (`Emby.Server.Implementations/ScheduledTasks/Tasks/ChapterImagesTask.cs`),
//! daily at 2:00 for at most four hours: every video's chapter pictures
//! brought up to date (`chapter_image_refresh`). A video that failed is
//! not tried again until its file changes: `chapter-failures.txt` in the
//! cache folder lists them, `|`-separated, as the file's path followed by
//! its write time in ticks.

use std::path::Path;

use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;

use crate::dto::task_trigger_dto;
use crate::images::chapter_image_refresh;
use crate::images::chapter_image_refresh::ChapterOutcome;
use crate::images::chapter_image_refresh::Extraction;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// .NET ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// Four hours in ticks.
const MAX_RUNTIME_TICKS: i64 = 4 * 3600 * TICKS_PER_SECOND;
/// The failures file's name in the cache folder.
const FAILURES_FILE: &str = "chapter-failures.txt";

/// The Extract Chapter Images task.
#[derive(Debug, Default)]
pub struct ChapterImagesTask;

impl ScheduledTask for ChapterImagesTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.ChapterImagesTask"
    }

    fn key(&self) -> &'static str {
        "RefreshChapterImages"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskRefreshChapterImages"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskRefreshChapterImagesDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::DailyTrigger,
            time_of_day_ticks: Some(task_trigger_dto::time_of_day_ticks(2)),
            max_runtime_ticks: Some(MAX_RUNTIME_TICKS),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
            let state = context.state;
            let videos = state.database.trickplay().videos().await.map_err(failed)?;
            let failures_path = state.environment.paths.cache_dir.join(FAILURES_FILE);
            let mut failures = read_failures(&failures_path).await;
            for (done, video) in videos.iter().enumerate() {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                let Some(item) = state.database.items().get(video.id).await.map_err(failed)? else {
                    continue;
                };
                let ticks = foxden_core::dotnet_date::ticks(item.dates.date_modified);
                let key = format!("{}{ticks}", video.path);
                let extraction = if failures
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&key))
                {
                    Extraction::Skipped
                } else {
                    Extraction::Allowed
                };
                let refreshed = tokio::select! {
                    () = context.cancel.cancelled() => return Err(TaskFailure::Cancelled),
                    refreshed = chapter_image_refresh::refresh(state, &item, extraction) => refreshed,
                };
                match refreshed {
                    Ok(ChapterOutcome::Done) => {}
                    Ok(ChapterOutcome::Failed) => {
                        failures.push(key);
                        write_failures(&failures_path, &failures).await;
                    }
                    Err(error) => {
                        tracing::error!(path = %video.path, %error, "Error refreshing chapter images");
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

/// The failures recorded so far (none when the file cannot be read).
async fn read_failures(path: &Path) -> Vec<String> {
    let Ok(text) = tokio::fs::read_to_string(path).await else {
        return Vec::new();
    };
    let mut failures = Vec::new();
    for failure in text.split('|') {
        if !failure.is_empty() {
            failures.push(failure.to_owned());
        }
    }
    failures
}

/// Records `failures` (a failure to write is logged).
async fn write_failures(path: &Path, failures: &[String]) {
    if let Some(folder) = path.parent()
        && let Err(error) = tokio::fs::create_dir_all(folder).await
    {
        tracing::warn!(%error, "Unable to record chapter image failures");
        return;
    }
    if let Err(error) = tokio::fs::write(path, failures.join("|")).await {
        tracing::warn!(%error, "Unable to record chapter image failures");
    }
}
