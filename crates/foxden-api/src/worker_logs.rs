//! `WorkerLogs`: where a job's ffmpeg, or each worker of a segment-
//! parallel group, writes its log (`FFmpeg.Transcode-...` files).

use std::path::PathBuf;

use foxden_media::EncodingJob;
use foxden_media::transcode_manager;

use crate::AppState;

/// Where a job's ffmpeg (or each of its workers) logs.
#[derive(Debug, Clone)]
pub(crate) struct WorkerLogs {
    pub(crate) folder: PathBuf,
    prefix: &'static str,
    source_id: String,
}

impl WorkerLogs {
    pub(crate) fn of(state: &AppState, job: &EncodingJob) -> Self {
        Self {
            folder: state.environment.paths.log_dir.clone(),
            prefix: log_prefix(job),
            source_id: job
                .request
                .media_source_id
                .clone()
                .unwrap_or_else(|| job.media_source.id.clone()),
        }
    }

    /// A new log file's path.
    pub(crate) fn next_file(&self) -> PathBuf {
        transcode_manager::ffmpeg_log_file(&self.folder, self.prefix, &self.source_id)
    }
}

/// `FFmpeg.Transcode-`, or `Remux-`/`DirectStream-` when the video (and
/// the audio) are copied.
fn log_prefix(job: &EncodingJob) -> &'static str {
    match (job.is_video_request, job.copies_video(), job.copies_audio()) {
        (true, true, true) | (false, _, true) => "FFmpeg.Remux-",
        (true, true, false) => "FFmpeg.DirectStream-",
        _ => "FFmpeg.Transcode-",
    }
}
