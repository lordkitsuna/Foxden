//! `SegmentCleaner`: every so often, deletes the HLS segments the client
//! has long since downloaded (Jellyfin's `TranscodingSegmentCleaner`).

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::job_pacing::PacingSource;
use crate::transcoding_job::TranscodingJob;

/// Ten million ticks a second.
const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// The fewest seconds kept behind the download position.
const MIN_KEEP_SECONDS: i32 = 20;

/// A job's segment cleaner.
pub(crate) struct SegmentCleaner {
    pub job: Arc<TranscodingJob>,
    pub settings: PacingSource,
    pub interval: Duration,
    /// Before deleting (1.5 s).
    pub delete_delay: Duration,
    pub segment_length_seconds: i64,
}

impl SegmentCleaner {
    /// Ticks until ffmpeg exits or the job is stopped.
    pub async fn run(self) {
        loop {
            tokio::select! {
                () = tokio::time::sleep(self.interval) => {}
                () = self.job.wait_exit() => return,
            }
            if self.job.has_exited() || self.job.pacing_stopped() {
                return;
            }
            let settings = (self.settings)();
            if !settings.enable_segment_deletion {
                continue;
            }
            let keep = i64::from(settings.segment_keep_seconds.max(MIN_KEEP_SECONDS));
            let download_ticks = self.job.download_position_ticks().unwrap_or(0);
            let Some(last) = last_deletable(download_ticks, keep, self.segment_length_seconds)
            else {
                continue;
            };
            tokio::time::sleep(self.delete_delay).await;
            let playlist = self.job.identity.path.clone();
            let deleted =
                tokio::task::spawn_blocking(move || delete_segments(&playlist, 0, last)).await;
            if let Ok(Err(error)) = deleted {
                tracing::debug!(%error, "error deleting segment files");
            }
        }
    }
}

/// The last segment index to delete: those wholly more than `keep`
/// seconds behind the download position (`Convert.ToInt64` of its
/// seconds rounds half to even).
fn last_deletable(download_ticks: i64, keep_seconds: i64, segment_length: i64) -> Option<i64> {
    #[expect(clippy::cast_precision_loss, reason = "TimeSpan.TotalSeconds")]
    #[expect(clippy::cast_possible_truncation, reason = "Convert.ToInt64")]
    let download_seconds = (download_ticks as f64 / TICKS_PER_SECOND).round_ties_even() as i64;
    if download_seconds <= 0 || download_seconds <= keep_seconds || segment_length <= 0 {
        return None;
    }
    let last = (download_seconds - keep_seconds) / segment_length;
    (last > 0).then_some(last)
}

/// `DeleteHlsSegmentFiles`: the files beside the playlist whose name,
/// without extension and with the playlist's name taken out, is an index
/// from `first` to `last`.
fn delete_segments(playlist: &Path, first: i64, last: i64) -> io::Result<()> {
    let (Some(directory), Some(name)) = (playlist.parent(), playlist.file_stem()) else {
        return Ok(());
    };
    let name = name.to_string_lossy();
    let mut failure = None;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let Some(stem) = path.file_stem() else {
            continue;
        };
        let index = stem
            .to_string_lossy()
            .replace(name.as_ref(), "")
            .parse::<i64>();
        if let Ok(index) = index
            && (first..=last).contains(&index)
        {
            tracing::debug!(path = %path.display(), "deleting HLS segment file");
            if let Err(error) = fs::remove_file(&path) {
                failure = Some(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::delete_segments;
    use super::last_deletable;

    const SECOND: i64 = 10_000_000;

    #[test]
    fn deletable_segments() {
        assert_eq!(last_deletable(60 * SECOND, 20, 6), Some(6));
        assert_eq!(
            last_deletable(20 * SECOND, 20, 6),
            None,
            "within the kept time"
        );
        assert_eq!(
            last_deletable(25 * SECOND, 20, 6),
            None,
            "index 0 is never alone"
        );
        assert_eq!(
            last_deletable(SECOND * 205 / 10, 20, 1),
            None,
            "20.5 s rounds to 20"
        );
        assert_eq!(
            last_deletable(SECOND * 215 / 10, 20, 1),
            Some(2),
            "21.5 s rounds to 22"
        );
        assert_eq!(last_deletable(60 * SECOND, 20, 0), None);
    }

    #[test]
    fn segment_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        for name in [
            "abc.m3u8",
            "abc-1.mp4",
            "abc0.mp4",
            "abc3.mp4",
            "abc4.mp4",
            "other2.ts",
            "x.log",
        ] {
            fs::write(temp.path().join(name), b"").expect("file");
        }
        delete_segments(&temp.path().join("abc.m3u8"), 0, 3).expect("deleted");
        let mut left: Vec<String> = fs::read_dir(temp.path())
            .expect("folder")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["abc-1.mp4", "abc.m3u8", "abc4.mp4", "other2.ts", "x.log"]
        );
    }
}
