//! `AudioNormalizationTask`: Jellyfin's "Audio Normalization", daily: the
//! integrated loudness (EBU R128) of the tracks and albums of libraries
//! with `EnableLUFSScan`, which clients turn into `NormalizationGain`
//! (-18 LUFS less it). As in Jellyfin, an album needs more than one
//! track, and a track with a ReplayGain tag or a value is left alone.
//! Unlike Jellyfin, each file is decoded once (`foxden_media::Loudness`):
//! an album's tracks give their own values and, gated together, the
//! album's. Values stay until what they measured changes (migration
//! 0043), so a run only measures what is new. A track whose file cannot
//! be measured is recorded by its path and write time (migration 0049,
//! kept in the database so a restart does not decode it again): its
//! album is then left without a value, as in Jellyfin, and neither is
//! decoded again until the file changes or 30 days have passed.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_db::LoudnessTrack;
use foxden_media::Loudness;
use foxden_media::LoudnessError;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskTriggerInfo;
use foxden_os::background;

use crate::AppState;
use crate::dto::task_trigger_dto;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// The Audio Normalization task.
#[derive(Debug, Default)]
pub struct AudioNormalizationTask;

impl ScheduledTask for AudioNormalizationTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.ScheduledTasks.Tasks.AudioNormalizationTask"
    }

    fn is_configurable(&self) -> bool {
        false
    }

    fn key(&self) -> &'static str {
        "AudioNormalization"
    }

    fn name_phrase(&self) -> &'static str {
        "TaskAudioNormalization"
    }

    fn description_phrase(&self) -> &'static str {
        "TaskAudioNormalizationDescription"
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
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
            (context.progress)(0.0);
            let failed = |error: foxden_db::Error| TaskFailure::Failed(error.to_string());
            let state = context.state;
            let Some(ffmpeg) = state
                .media
                .ffmpeg
                .as_ref()
                .map(|found| found.ffmpeg.clone())
            else {
                return Err(TaskFailure::Failed("ffmpeg is not available".to_owned()));
            };
            let loudness = state.database.loudness();
            let mut albums = Vec::new();
            let mut tracks = Vec::new();
            for library in state.database.libraries().all().await.map_err(failed)? {
                if library.options.enable_lufs_scan {
                    let found = loudness.unmeasured(library.id).await.map_err(failed)?;
                    albums.extend(found.albums);
                    tracks.extend(found.tracks);
                }
            }
            let total = albums.len() + tracks.len();
            let mut done = 0;
            for album in albums {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                report(&context, done, total);
                done += 1;
                // Jellyfin's ffmpeg fails the whole album when a track
                // fails; one left out here would skew it, so none is set,
                // and after a failure only the tracks that need their own
                // value are decoded.
                let mut measured = Vec::new();
                let mut complete = true;
                for track in &album.tracks {
                    if !complete && !track.unmeasured {
                        continue;
                    }
                    let Some(found) = measure_or_record(state, &ffmpeg, track).await? else {
                        complete = false;
                        measured.clear();
                        continue;
                    };
                    if track.unmeasured {
                        save(state, track.id, found.lufs()).await?;
                    }
                    if complete {
                        measured.push(found);
                    }
                }
                if complete {
                    save(state, album.id, Loudness::combined_lufs(&measured)).await?;
                }
            }
            for track in tracks {
                if context.cancel.is_cancelled() {
                    return Err(TaskFailure::Cancelled);
                }
                report(&context, done, total);
                done += 1;
                if let Some(found) = measure_or_record(state, &ffmpeg, &track).await? {
                    save(state, track.id, found.lufs()).await?;
                }
            }
            (context.progress)(100.0);
            Ok(())
        })
    }
}

fn report(context: &TaskContext<'_>, done: usize, total: usize) {
    #[expect(clippy::cast_precision_loss, reason = "a share")]
    (context.progress)(100.0 * done as f64 / total.max(1) as f64);
}

/// `track` measured on a blocking thread; none (logged) when it fails.
/// A failure of the file itself (ffmpeg cannot read it, or its format
/// cannot be measured) is recorded, so neither the track nor its album
/// is decoded again until the file changes (`record_failure`); ffmpeg
/// not starting, or the thread stopping, is only tried again next time.
///
/// # Errors
/// Recording the failure fails.
async fn measure_or_record(
    state: &AppState,
    ffmpeg: &Path,
    track: &LoudnessTrack,
) -> Result<Option<Loudness>, TaskFailure> {
    let ffmpeg = ffmpeg.to_path_buf();
    let path = PathBuf::from(&track.path);
    let (channels, rate) = (track.channels, track.sample_rate);
    let result =
        background::spawn_blocking(move || Loudness::measure(&ffmpeg, &path, channels, rate)).await;
    let error = match result {
        Ok(Ok(found)) => return Ok(Some(found)),
        Ok(Err(error)) => error,
        Err(error) => {
            tracing::warn!(path = %track.path, %error, "loudness measuring stopped");
            return Ok(None);
        }
    };
    tracing::warn!(path = %track.path, %error, "loudness not measured");
    if !matches!(error, LoudnessError::Spawn(_)) {
        state
            .database
            .loudness()
            .record_failure(track)
            .await
            .map_err(|error| TaskFailure::Failed(error.to_string()))?;
    }
    Ok(None)
}

async fn save(state: &AppState, item: ItemId, lufs: f64) -> Result<(), TaskFailure> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "stored as real, as Jellyfin's float"
    )]
    let lufs = lufs as f32;
    state
        .database
        .loudness()
        .set(item, lufs)
        .await
        .map_err(|error| TaskFailure::Failed(error.to_string()))
}
