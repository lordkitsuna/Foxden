//! `ChapterImagesTask`: Jellyfin's "Extract Chapter Images"
//! (`Emby.Server.Implementations/ScheduledTasks/Tasks/ChapterImagesTask.cs`),
//! daily at 2:00 for at most four hours: every video's chapter pictures
//! brought up to date (`chapter_image_refresh`). Unlike Jellyfin, which
//! visits every video, only the videos with something to do are loaded
//! (`ChapterPictureRepository::videos_to_refresh`): in libraries that
//! extract, a chapter without its picture; elsewhere, a chapter still
//! linked to one. A video that failed is not tried again until its file
//! changes: `chapter-failures.txt` in the cache folder lists them,
//! `|`-separated, as the file's path followed by its write time in ticks;
//! the file is written once, when the run ends.

use std::collections::HashSet;
use std::path::Path;

use foxden_core::ticks;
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

/// Four hours in ticks.
const MAX_RUNTIME_TICKS: i64 = 4 * 3600 * ticks::PER_SECOND;
/// The failures file's name in the cache folder.
const FAILURES_FILE: &str = "chapter-failures.txt";

/// The Extract Chapter Images task.
#[derive(Debug, Default)]
pub struct ChapterImagesTask;

impl ScheduledTask for ChapterImagesTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.ChapterImagesTask"
    }

    fn is_configurable(&self) -> bool {
        false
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
            let failures_path = context
                .state
                .environment
                .paths
                .cache_dir
                .join(FAILURES_FILE);
            let mut failures = Failures::read(&failures_path).await;
            let refreshed = refresh_all(&context, &mut failures).await;
            // Also when the run was cancelled (its four hours are up):
            // the failures found so far are not tried again.
            if failures.changed {
                failures.write(&failures_path).await;
            }
            refreshed?;
            (context.progress)(100.0);
            Ok(())
        })
    }
}

/// Refreshes the videos with chapter work, noting new failures.
async fn refresh_all(
    context: &TaskContext<'_>,
    failures: &mut Failures,
) -> Result<(), TaskFailure> {
    let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
    let state = context.state;
    let mut extracting = Vec::new();
    for library in state.database.libraries().all().await.map_err(failed)? {
        if library.options.enable_chapter_image_extraction {
            extracting.push(library.id);
        }
    }
    let videos = state
        .database
        .chapter_pictures()
        .videos_to_refresh(&extracting)
        .await
        .map_err(failed)?;
    for (done, video) in videos.iter().enumerate() {
        if context.cancel.is_cancelled() {
            return Err(TaskFailure::Cancelled);
        }
        let Some(item) = state.database.items().get(video.id).await.map_err(failed)? else {
            continue;
        };
        let ticks = foxden_core::dotnet_date::ticks(item.dates.date_modified);
        let key = format!("{}{ticks}", video.path);
        let extraction = if failures.contains(&key) {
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
            Ok(ChapterOutcome::Failed) => failures.add(key),
            Err(error) => {
                tracing::error!(path = %video.path, %error, "Error refreshing chapter images");
            }
        }
        #[expect(clippy::cast_precision_loss, reason = "counts of videos")]
        let share = (done + 1) as f64 / videos.len() as f64;
        (context.progress)(100.0 * share);
    }
    Ok(())
}

/// The videos whose extraction failed, as `chapter-failures.txt` lists
/// them (compared ignoring case, as Jellyfin does).
#[derive(Debug, Default)]
struct Failures {
    /// As read and added, in order.
    listed: Vec<String>,
    /// The same, lower-cased, to look up.
    keys: HashSet<String>,
    /// Whether one was added since the file was read.
    changed: bool,
}

impl Failures {
    /// The failures recorded so far (none when the file cannot be read).
    async fn read(path: &Path) -> Self {
        let mut failures = Self::default();
        let Ok(text) = tokio::fs::read_to_string(path).await else {
            return failures;
        };
        for failure in text.split('|') {
            if !failure.is_empty() && failures.keys.insert(failure.to_ascii_lowercase()) {
                failures.listed.push(failure.to_owned());
            }
        }
        failures
    }

    fn contains(&self, key: &str) -> bool {
        self.keys.contains(&key.to_ascii_lowercase())
    }

    fn add(&mut self, key: String) {
        if self.keys.insert(key.to_ascii_lowercase()) {
            self.listed.push(key);
            self.changed = true;
        }
    }

    /// Records the failures (a failure to write is logged).
    async fn write(&self, path: &Path) {
        if let Some(folder) = path.parent()
            && let Err(error) = tokio::fs::create_dir_all(folder).await
        {
            tracing::warn!(%error, "Unable to record chapter image failures");
            return;
        }
        if let Err(error) = tokio::fs::write(path, self.listed.join("|")).await {
            tracing::warn!(%error, "Unable to record chapter image failures");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_found_ignoring_case_and_added_once() {
        let mut failures = Failures::default();
        failures.add("/Movies/Heat.mkv638000000000000000".to_owned());
        assert!(failures.contains("/movies/heat.MKV638000000000000000"));
        assert!(!failures.contains("/movies/heat.mkv638000000000000001"));
        failures.add("/movies/heat.mkv638000000000000000".to_owned());
        assert_eq!(
            failures.listed,
            ["/Movies/Heat.mkv638000000000000000"],
            "listed once, as first written"
        );
        assert!(failures.changed, "to be written");
    }
}
