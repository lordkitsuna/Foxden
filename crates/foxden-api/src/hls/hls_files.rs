//! `HlsFiles`: where a playback's ffmpeg writes its playlist and
//! segments, and what of it is written.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use foxden_media::EncodingJob;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcoding_job::TranscodingJob;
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
        self.newest_segment(&job).await
    }

    /// The newest segment one ffmpeg (`job`) has written: the one recorded
    /// last, moved on while the next segment's file exists and was written
    /// since the job started (a seek's restart keeps an earlier job's
    /// files). Only a job with none recorded yet has the folder listed
    /// (`GetLastTranscodingFile`). The files are looked at on a blocking
    /// thread.
    pub(crate) async fn newest_segment(&self, job: &TranscodingJob) -> Option<i32> {
        let files = self.clone();
        let known = job.newest_segment();
        let since = job.started_at();
        let newest = tokio::task::spawn_blocking(move || files.newest_from(known, since))
            .await
            .ok()??;
        job.record_newest_segment(newest);
        Some(newest)
    }

    /// `newest_segment` on the blocking thread.
    fn newest_from(&self, known: Option<i32>, since: SystemTime) -> Option<i32> {
        let mut index = match known {
            Some(index) => index,
            None => self.last_index()?,
        };
        while self.written_since(index + 1, since) {
            index += 1;
        }
        Some(index)
    }

    /// Whether segment `index` exists and was written at `since` or later.
    fn written_since(&self, index: i32, since: SystemTime) -> bool {
        fs::metadata(self.segment(index))
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified >= since)
    }

    /// `GetLastTranscodingFile`'s index: the segment modified last, from a
    /// listing of the transcode folder.
    fn last_index(&self) -> Option<i32> {
        let directory = self.playlist.parent()?;
        let stem = self.stem().to_lowercase();
        let extension = self.extension.to_lowercase();
        let mut last: Option<(SystemTime, i32)> = None;
        for entry in fs::read_dir(directory).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Some(index) = name
                .strip_prefix(&stem)
                .and_then(|rest| rest.strip_suffix(&extension))
                .and_then(|number| number.parse::<i32>().ok())
            else {
                continue;
            };
            let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) else {
                continue;
            };
            if last.is_none_or(|(time, _)| modified > time) {
                last = Some((modified, index));
            }
        }
        last.map(|(_, index)| index)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;
    use std::time::SystemTime;

    use super::HlsFiles;

    fn files(folder: &Path) -> HlsFiles {
        HlsFiles {
            playlist: folder.join("abc.m3u8"),
            extension: ".ts".to_owned(),
        }
    }

    #[test]
    fn the_newest_segment_moves_on_by_the_next_files() {
        let folder = tempfile::tempdir().expect("temp dir");
        let files = files(folder.path());
        let before = SystemTime::now() - Duration::from_secs(60);
        assert_eq!(files.newest_from(None, before), None, "nothing written");
        for index in 3..6 {
            fs::write(files.segment(index), b"x").expect("segment");
        }
        fs::write(folder.path().join("other9.ts"), b"x").expect("another playback");
        fs::write(folder.path().join("abc.m3u8"), b"x").expect("the playlist");
        assert_eq!(
            files.newest_from(Some(3), before),
            Some(5),
            "moved on from the one known"
        );
        assert_eq!(files.newest_from(Some(7), before), Some(7), "never back");
        let later = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(
            files.newest_from(Some(3), later),
            Some(3),
            "files from before the job do not count"
        );
        let listed = files.newest_from(None, before).expect("a segment");
        assert!(
            (3..6).contains(&listed),
            "the folder listed when none is known: {listed}"
        );
    }
}
