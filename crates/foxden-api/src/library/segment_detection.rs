//! Intros and credits found by comparing the audio of a season's episodes
//! (ADR 0031, extension `AudioSegments`): each episode's first and last
//! quarter (at most 10 minutes) is fingerprinted, the season compared
//! (`foxden_media::season_segments`), the boundaries moved to keyframes, and
//! the result stored under the provider "Audio Fingerprint". Seasons whose
//! episodes were all analysed as they are now are skipped, and an
//! episode's fingerprints are kept (`episode_fingerprints`), so a season
//! with a new episode decodes only the new or changed ones.

use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::SegmentKind;
use foxden_core::ticks;
use foxden_db::EpisodeFile;
use foxden_db::StoredFingerprints;
use foxden_db::StoredSegment;
use foxden_media::audio_fingerprint;
use foxden_media::audio_fingerprint::AudioPart;
use foxden_media::season_segments;
use foxden_media::season_segments::EpisodeAudio;
use foxden_media::season_segments::EpisodeSegments;
use foxden_media::season_segments::Span;
use foxden_os::background;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::items::media_segments_routes;
use crate::tasks::scheduled_task::TaskFailure;

/// The provider's name, as `DisabledMediaSegmentProviders` names it by
/// the MD5 of the lower-cased name.
pub const AUDIO_PROVIDER_NAME: &str = "Audio Fingerprint";

/// The share of the run time fingerprinted at each end, and its cap.
const PART_SHARE: f64 = 0.25;
const MAX_PART_SECONDS: f64 = 600.0;

/// Analyses the seasons with new or changed episodes, reporting progress
/// from 0 to 100.
///
/// # Errors
/// Cancelled, or the database fails.
pub async fn detect_all(
    state: &AppState,
    progress: &(dyn Fn(f64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<(), TaskFailure> {
    if !state.config.extensions().audio_segments {
        return Ok(());
    }
    let Some(ffmpeg) = &state.media.ffmpeg else {
        tracing::info!("No ffmpeg: media segments are not detected from audio");
        return Ok(());
    };
    let repository = state.database.media_segments();
    let episodes = repository.season_episodes().await.map_err(failed)?;
    let analysed = repository.analysed().await.map_err(failed)?;
    let seasons = seasons_to_analyse(&episodes, &analysed);
    let mut libraries: HashMap<ItemId, bool> = HashMap::new();
    for (done, season) in seasons.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(TaskFailure::Cancelled);
        }
        if provider_enabled(state, season, &mut libraries).await? {
            analyse_season(state, &ffmpeg.ffmpeg, season, cancel).await?;
        }
        #[expect(clippy::cast_precision_loss, reason = "counts of seasons")]
        let share = (done + 1) as f64 / seasons.len() as f64;
        progress(100.0 * share);
    }
    Ok(())
}

/// The seasons (episodes in order) with an episode not analysed as it is
/// now.
fn seasons_to_analyse<'a>(
    episodes: &'a [EpisodeFile],
    analysed: &HashMap<ItemId, DateTime<Utc>>,
) -> Vec<&'a [EpisodeFile]> {
    let mut seasons = Vec::new();
    for season in episodes.chunk_by(|left, right| left.season_id == right.season_id) {
        let changed = season
            .iter()
            .any(|episode| analysed.get(&episode.id) != Some(&episode.date_modified));
        if changed {
            seasons.push(season);
        }
    }
    seasons
}

/// Whether the season's library leaves the provider on (remembered per
/// library).
async fn provider_enabled(
    state: &AppState,
    season: &[EpisodeFile],
    libraries: &mut HashMap<ItemId, bool>,
) -> Result<bool, TaskFailure> {
    let Some(library_id) = season.first().and_then(|episode| episode.library_id) else {
        return Ok(true);
    };
    if let Some(enabled) = libraries.get(&library_id) {
        return Ok(*enabled);
    }
    let enabled =
        !media_segments_routes::provider_disabled(state, Some(library_id), AUDIO_PROVIDER_NAME)
            .await
            .map_err(|error| TaskFailure::Failed(format!("{error:?}")))?;
    libraries.insert(library_id, enabled);
    Ok(enabled)
}

/// Fingerprints, compares and stores one season.
async fn analyse_season(
    state: &AppState,
    ffmpeg: &Path,
    season: &[EpisodeFile],
    cancel: &CancellationToken,
) -> Result<(), TaskFailure> {
    let fingerprints = state.database.episode_fingerprints();
    let ids: Vec<ItemId> = season.iter().map(|episode| episode.id).collect();
    let mut kept = fingerprints.of_items(&ids).await.map_err(failed)?;
    let mut audio = Vec::with_capacity(season.len());
    for episode in season {
        if cancel.is_cancelled() {
            return Err(TaskFailure::Cancelled);
        }
        let current = kept
            .remove(&episode.id)
            .filter(|stored| stored.is_current(episode.date_modified, episode.run_time_ticks));
        if let Some(stored) = current {
            audio.push(episode_audio_of(stored));
            continue;
        }
        let Some(taken) = take_fingerprints(ffmpeg, episode).await else {
            audio.push(EpisodeAudio::default());
            continue;
        };
        fingerprints.save(&taken).await.map_err(failed)?;
        audio.push(episode_audio_of(taken));
    }
    let found = background::spawn_blocking(move || season_segments::detect(&audio))
        .await
        .map_err(|error| TaskFailure::Failed(error.to_string()))?;
    let repository = state.database.media_segments();
    for (episode, segments) in season.iter().zip(found) {
        let keyframes = state
            .database
            .items()
            .keyframes_of(episode.id)
            .await
            .map_err(failed)?
            .map(|data| data.keyframe_ticks)
            .unwrap_or_default();
        let stored = stored_segments(episode.id, segments, &keyframes);
        repository
            .replace(episode.id, AUDIO_PROVIDER_NAME, &stored)
            .await
            .map_err(failed)?;
    }
    repository.mark_analysed(season).await.map_err(failed)?;
    Ok(())
}

/// The episode's fingerprints, taken from its file; none when it has no
/// run time or ffmpeg cannot read its audio (not stored, so tried again
/// when the season is next analysed).
async fn take_fingerprints(ffmpeg: &Path, episode: &EpisodeFile) -> Option<StoredFingerprints> {
    let run_time = episode.run_time_ticks.filter(|ticks| *ticks > 0)?;
    let seconds = ticks::to_seconds(run_time);
    let part = (seconds * PART_SHARE).min(MAX_PART_SECONDS);
    let file = Path::new(&episode.path);
    let start =
        audio_fingerprint::fingerprint(ffmpeg, file, AudioPart::Start { seconds: part }).await;
    let end = audio_fingerprint::fingerprint(ffmpeg, file, AudioPart::End { seconds: part }).await;
    match (start, end) {
        (Ok(start), Ok(end)) => Some(StoredFingerprints {
            item_id: episode.id,
            date_modified: episode.date_modified,
            run_time_ticks: run_time,
            start,
            end,
            end_offset_ticks: run_time - ticks::from_seconds(part),
        }),
        (Err(error), _) | (_, Err(error)) => {
            tracing::warn!("Cannot fingerprint the audio of {}: {error}", episode.path);
            None
        }
    }
}

/// What the comparison takes from an episode's fingerprints.
fn episode_audio_of(stored: StoredFingerprints) -> EpisodeAudio {
    EpisodeAudio {
        start: stored.start,
        end: stored.end,
        end_offset_ticks: stored.end_offset_ticks,
    }
}

/// The rows for what an episode got, boundaries on keyframes.
fn stored_segments(
    item: ItemId,
    segments: EpisodeSegments,
    keyframes: &[i64],
) -> Vec<StoredSegment> {
    let mut stored = Vec::new();
    let spans = [
        (SegmentKind::Intro, segments.intro),
        (SegmentKind::Outro, segments.credits),
    ];
    for (kind, span) in spans {
        let Some(Span {
            start_ticks,
            end_ticks,
        }) = span
        else {
            continue;
        };
        let start = season_segments::snap_to_keyframe(start_ticks, keyframes);
        let end = season_segments::snap_to_keyframe(end_ticks, keyframes);
        if end <= start {
            continue;
        }
        stored.push(StoredSegment {
            id: media_segments_routes::segment_id(item, kind, start),
            item_id: item,
            kind,
            start_ticks: start,
            end_ticks: end,
            provider_id: AUDIO_PROVIDER_NAME.to_owned(),
        });
    }
    stored
}

fn failed(error: foxden_db::Error) -> TaskFailure {
    TaskFailure::Failed(error.to_string())
}
