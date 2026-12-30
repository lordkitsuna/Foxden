//! `LyricScheduledTask`: Jellyfin's "Download missing lyrics"
//! (`MediaBrowser.Providers/Lyric/LyricScheduledTask.cs`), daily: each
//! track without lyrics, in a library that enabled LRCLIB (ADR 0067),
//! looked up by exact match and the lyrics saved.
//!
//! Unlike Jellyfin, a track LRCLIB had nothing for is not asked about
//! again for 30 days (`lyrics_misses`), a track whose lyrics were deleted
//! is left alone, and a run stops when LRCLIB cannot be reached rather
//! than waiting out every track.

use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::Item;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;
use foxden_providers::LrcLibError;

use crate::items::lrclib_lyrics;
use crate::items::lrclib_lyrics::Lookup;
use crate::items::lrclib_lyrics::LookupError;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// A day in ticks.
const DAY_TICKS: i64 = 24 * 3600 * 10_000_000;

/// How long a track LRCLIB had nothing for is left alone.
const MISS_KEPT_DAYS: i64 = 30;

/// The Download missing lyrics task.
#[derive(Debug, Default)]
pub struct LyricScheduledTask;

impl ScheduledTask for LyricScheduledTask {
    fn type_name(&self) -> &'static str {
        "MediaBrowser.Providers.Lyric.LyricScheduledTask"
    }

    fn is_configurable(&self) -> bool {
        false
    }

    fn key(&self) -> &'static str {
        "DownloadLyrics"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskDownloadMissingLyrics"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskDownloadMissingLyricsDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        vec![TaskTriggerInfo {
            r#type: TaskTriggerInfoType::IntervalTrigger,
            interval_ticks: Some(DAY_TICKS),
            ..TaskTriggerInfo::default()
        }]
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            (context.progress)(0.0);
            let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
            let state = context.state;
            let misses = state.database.lyrics_misses();
            let missed_before = Utc::now() - TimeDelta::days(MISS_KEPT_DAYS);
            let mut tracks = Vec::new();
            for library in state.database.libraries().all().await.map_err(failed)? {
                if lrclib_lyrics::is_enabled(&library.options) {
                    let found = misses
                        .tracks_to_look_up(library.id, missed_before)
                        .await
                        .map_err(failed)?;
                    tracks.extend(found);
                }
            }
            let total = tracks.len();
            for (done, id) in tracks.into_iter().enumerate() {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                #[expect(clippy::cast_precision_loss, reason = "a share")]
                (context.progress)(100.0 * done as f64 / total as f64);
                let Some(mut track) = state.database.items().get(id).await.map_err(failed)? else {
                    continue;
                };
                if has_deleted_lyrics(&track) {
                    continue;
                }
                match lrclib_lyrics::download_exact(state, &mut track).await {
                    Ok(Lookup::Saved) => {}
                    Ok(Lookup::Missed | Lookup::Unsearchable) => {
                        misses.record(id, Utc::now()).await.map_err(failed)?;
                    }
                    // LRCLIB refused this track (a length it does not take).
                    Err(LookupError::Provider(LrcLibError::Status(status)))
                        if status.is_client_error() && status.as_u16() != 429 =>
                    {
                        misses.record(id, Utc::now()).await.map_err(failed)?;
                    }
                    Err(LookupError::Provider(error)) => {
                        return Err(TaskFailure::Failed(error.to_string()));
                    }
                    Err(error @ LookupError::Save(_)) => {
                        tracing::error!(item = %id, %error, "lyrics cannot be downloaded");
                    }
                }
            }
            (context.progress)(100.0);
            Ok(())
        })
    }
}

/// Whether the user deleted the track's lyrics (ADR 0023 hides them).
fn has_deleted_lyrics(track: &Item) -> bool {
    track.file.as_ref().is_some_and(|file| {
        file.hidden_sidecars
            .iter()
            .any(|path| foxden_naming::extensions::is_lyric(path))
    })
}
