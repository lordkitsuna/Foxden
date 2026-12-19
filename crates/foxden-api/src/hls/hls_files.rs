//! `HlsFiles`: where a playback's ffmpeg writes its playlist and
//! segments, and what of it is written.

use std::path::PathBuf;
use std::time::SystemTime;

use foxden_media::EncodingJob;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcoding_job::TranscodingJobKind;

use crate::HlsCall;

/// Where a playback's ffmpeg writes.
#[derive(Debug, Clone)]
pub(crate) struct HlsFiles {
    pub(crate) playlist: PathBuf,
    pub(crate) extension: String,
}

impl HlsFiles {
    /// `StreamingHelpers.GetOutputFilePath`: one output per media file, user
    /// agent, device and play session.
    pub(crate) fn of(call: &HlsCall, job: &EncodingJob, extension: &str) -> Self {
        let data = format!(
            "{}-{}-{}-{}",
            job.media_source.path.as_deref().unwrap_or_default(),
            call.user_agent(),
            job.request.device_id.as_deref().unwrap_or_default(),
            job.request.play_session_id.as_deref().unwrap_or_default()
        );
        let name = foxden_core::md5_guid(&data).simple().to_string();
        HlsFiles {
            playlist: call.state.transcode_folder().join(format!("{name}.m3u8")),
            extension: extension.to_owned(),
        }
    }

    /// `GetSegmentPath`: `<stem><index><ext>` beside the playlist.
    pub(crate) fn segment(&self, index: i32) -> PathBuf {
        let stem = self.stem();
        self.playlist
            .with_file_name(format!("{stem}{index}{}", self.extension))
    }

    pub(crate) fn stem(&self) -> String {
        self.playlist
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// `GetLastTranscodingFile`: the segment written last.
    pub(crate) async fn last_file(&self) -> Option<PathBuf> {
        let directory = self.playlist.parent()?;
        let prefix = self.stem().to_lowercase();
        let mut entries = tokio::fs::read_dir(directory).await.ok()?;
        let mut last: Option<(SystemTime, PathBuf)> = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !name.starts_with(&prefix) || !name.ends_with(&self.extension) {
                continue;
            }
            let Ok(modified) = entry
                .metadata()
                .await
                .and_then(|metadata| metadata.modified())
            else {
                continue;
            };
            if last.as_ref().is_none_or(|(time, _)| modified > *time) {
                last = Some((modified, path));
            }
        }
        last.map(|(_, path)| path)
    }

    /// `GetCurrentTranscodingIndex`: the last segment's index while the
    /// job runs.
    pub(crate) async fn current_index(&self, manager: &TranscodeManager) -> Option<i32> {
        let job = manager.job_for_path(&self.playlist, TranscodingJobKind::Hls)?;
        if job.has_exited() {
            return None;
        }
        if let Some(frontier) = job.parallel_frontier() {
            return Some(frontier);
        }
        let file = self.last_file().await?;
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        stem.get(self.stem().len()..)?.parse().ok()
    }
}
