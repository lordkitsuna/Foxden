//! `TranscodingThrottler`: every few seconds, pauses ffmpeg when it has
//! got far enough ahead of what the client has downloaded, and resumes it
//! otherwise (Jellyfin's `TranscodingThrottler`).

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use crate::job_pacing::PacingSource;
use crate::transcoding_job::TranscodingJob;

/// Ten million ticks a second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// The smallest gap that pauses, whatever `ThrottleDelaySeconds` says.
const MIN_THRESHOLD_SECONDS: i32 = 60;

/// A job's throttler.
pub(crate) struct TranscodingThrottler {
    pub job: Arc<TranscodingJob>,
    pub settings: PacingSource,
    pub interval: Duration,
}

impl TranscodingThrottler {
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
            let threshold = settings.throttle_delay_seconds.max(MIN_THRESHOLD_SECONDS);
            if settings.enable_throttling && self.throttle_allowed(threshold) {
                self.job.pause_for_throttle().await;
            } else {
                self.job.resume_from_throttle().await;
            }
        }
    }

    fn throttle_allowed(&self, threshold_seconds: i32) -> bool {
        let inputs = self.job.throttle_inputs();
        let path = &self.job.identity.path;
        let output_size = || {
            fs::metadata(path)
                .ok()
                .and_then(|metadata| i64::try_from(metadata.len()).ok())
        };
        inputs.allows_throttle(threshold_seconds, output_size)
    }
}

/// What the gap is measured from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ThrottleInputs {
    pub transcoding_position_ticks: i64,
    pub download_position_ticks: i64,
    pub bytes_downloaded: i64,
    pub bytes_transcoded: Option<i64>,
}

impl ThrottleInputs {
    /// `IsThrottleAllowed`: HLS compares positions; progressive streams
    /// compare bytes, expecting the bytes of `threshold_seconds` ahead.
    pub fn allows_throttle(
        &self,
        threshold_seconds: i32,
        output_size: impl FnOnce() -> Option<i64>,
    ) -> bool {
        let gap_ticks = i64::from(threshold_seconds) * TICKS_PER_SECOND;
        if self.download_position_ticks > 0 && self.transcoding_position_ticks > 0 {
            return self.transcoding_position_ticks - self.download_position_ticks >= gap_ticks;
        }
        if self.bytes_downloaded > 0 && self.transcoding_position_ticks > 0 {
            let Some(bytes_transcoded) = self.bytes_transcoded.or_else(output_size) else {
                return false;
            };
            #[expect(clippy::cast_precision_loss, reason = "Jellyfin computes in doubles")]
            let target = bytes_transcoded as f64
                * (gap_ticks as f64 / self.transcoding_position_ticks as f64);
            #[expect(clippy::cast_precision_loss, reason = "Jellyfin computes in doubles")]
            let gap = (bytes_transcoded - self.bytes_downloaded) as f64;
            return gap >= target;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::ThrottleInputs;

    const SECOND: i64 = 10_000_000;

    #[test]
    fn hls_gaps() {
        let inputs = ThrottleInputs {
            transcoding_position_ticks: 100 * SECOND,
            download_position_ticks: 40 * SECOND,
            ..ThrottleInputs::default()
        };
        assert!(inputs.allows_throttle(60, || None), "60 s ahead");
        assert!(!inputs.allows_throttle(61, || None), "not 61 s");
        let nothing_yet = ThrottleInputs {
            download_position_ticks: 0,
            ..inputs
        };
        assert!(
            !nothing_yet.allows_throttle(60, || None),
            "no download position"
        );
    }

    #[test]
    fn progressive_gaps() {
        // 120 s transcoded into 12 MB: 60 s ahead is 6 MB.
        let inputs = ThrottleInputs {
            transcoding_position_ticks: 120 * SECOND,
            bytes_downloaded: 6_000_000,
            bytes_transcoded: Some(12_000_000),
            ..ThrottleInputs::default()
        };
        assert!(inputs.allows_throttle(60, || None));
        let behind = ThrottleInputs {
            bytes_downloaded: 6_000_001,
            ..inputs
        };
        assert!(!behind.allows_throttle(60, || None));
        let from_file = ThrottleInputs {
            bytes_transcoded: None,
            ..inputs
        };
        assert!(
            from_file.allows_throttle(60, || Some(12_000_000)),
            "the file's size"
        );
        assert!(!from_file.allows_throttle(60, || None), "no size");
    }
}
