//! `TranscodeSummaries`: what each device's transcode makes, for a
//! session's `TranscodingInfo` (Jellyfin's `ReportTranscodingProgress`).
//! Jellyfin writes the session at every progress line of ffmpeg; here a
//! request that a transcode serves records what it makes, and a session
//! read takes the live figures from the device's running ffmpeg (frame
//! rate, bit rate, completion), or a native encode's position from its
//! last segment. ffmpeg encodes in software (`none`); native GPU encodes
//! give no `HardwareAccelerationType`, as the API names no Vulkan.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use foxden_media::EncodingJob;
use foxden_media::media_backend::BackendKind;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_model::generated::enums::HardwareAccelerationType;
use foxden_model::generated::enums::TranscodeReason;
use foxden_model::generated::objects::TranscodingInfo;

/// A summary not refreshed for this long is forgotten at the next record.
const FORGET_AFTER: Duration = Duration::from_secs(6 * 60 * 60);
/// Devices kept at most (device ids come from clients); the least
/// recently recorded goes first.
const MAX_SUMMARIES: usize = 1024;

/// What one device's transcode makes.
#[derive(Debug, Clone)]
struct Summary {
    /// Everything but the live figures.
    info: TranscodingInfo,
    play_session_id: Option<String>,
    runtime_ticks: Option<i64>,
    /// Where the last request asked for (a native encode's segment).
    position_ticks: Option<i64>,
    recorded: Instant,
}

/// The summaries by device id.
#[derive(Debug, Default)]
pub struct TranscodeSummaries {
    by_device: Mutex<HashMap<String, Summary>>,
}

/// A request a transcode serves, as recorded.
#[derive(Debug, Clone, Copy)]
pub struct ServedRequest<'a> {
    pub job: &'a EncodingJob,
    pub backend: BackendKind,
    /// The output container ("ts", "mp4", "mkv").
    pub container: &'a str,
    /// Where the request starts, when it says (a segment's start).
    pub position_ticks: Option<i64>,
}

impl TranscodeSummaries {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Summary>> {
        self.by_device
            .lock()
            .expect("no code panics while holding the transcode summaries")
    }

    /// Records what `served` makes for its device (nothing without one).
    /// A remux counts too, both streams direct, as Jellyfin reports its
    /// ffmpeg job.
    pub fn record(&self, served: &ServedRequest<'_>) {
        let job = served.job;
        let Some(device_id) = job.request.device_id.clone() else {
            return;
        };
        let is_video_direct = job.video_stream.is_none() || job.copies_video();
        let is_audio_direct = job.audio_stream.is_none() || job.copies_audio();
        let (width, height) = job.output_size().unzip();
        // ffmpeg encodes in software here; the GPU's encodes are native.
        let hardware_acceleration_type = match served.backend {
            BackendKind::Ffmpeg | BackendKind::NativeRemux => Some(HardwareAccelerationType::None),
            BackendKind::Gpu => None,
        };
        let total = job.total_output_bitrate();
        let info = TranscodingInfo {
            audio_codec: job.actual_audio_codec().map(str::to_owned),
            video_codec: job.actual_video_codec().map(str::to_owned),
            container: Some(served.container.trim_start_matches('.').to_owned()),
            is_video_direct,
            is_audio_direct,
            bitrate: (total > 0).then_some(total),
            width,
            height,
            audio_channels: job.output_audio_channels,
            hardware_acceleration_type,
            transcode_reasons: reasons(job.request.transcode_reasons.as_deref()),
            ..TranscodingInfo::default()
        };
        let now = Instant::now();
        let summary = Summary {
            info,
            play_session_id: job.request.play_session_id.clone(),
            runtime_ticks: job.media_source.run_time_ticks,
            position_ticks: served.position_ticks,
            recorded: now,
        };
        let mut summaries = self.lock();
        summaries.retain(|_, summary| now.duration_since(summary.recorded) < FORGET_AFTER);
        if !summaries.contains_key(&device_id) && summaries.len() >= MAX_SUMMARIES {
            let oldest = summaries
                .iter()
                .min_by_key(|(_, summary)| summary.recorded)
                .map(|(device, _)| device.clone());
            if let Some(oldest) = oldest {
                summaries.remove(&oldest);
            }
        }
        summaries.insert(device_id, summary);
    }

    /// How many devices have a summary.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `TranscodingInfo` of `device_id`'s transcode, with the live
    /// figures of its running ffmpeg, if any.
    #[must_use]
    pub fn info(&self, device_id: &str, transcodes: &TranscodeManager) -> Option<TranscodingInfo> {
        let summary = self.lock().get(device_id).cloned()?;
        let mut info = summary.info;
        let running = summary
            .play_session_id
            .as_deref()
            .and_then(|session| transcodes.job_for_session(session))
            .filter(|job| !job.has_exited());
        let progress = running.map(|job| job.progress()).unwrap_or_default();
        info.framerate = progress.framerate;
        info.bitrate = progress.bitrate.or(info.bitrate);
        info.completion_percentage = progress
            .percent
            .or_else(|| completion(summary.position_ticks, summary.runtime_ticks));
        Some(info)
    }
}

/// `position` of `runtime`, in percent.
fn completion(position: Option<i64>, runtime: Option<i64>) -> Option<f64> {
    let (position, runtime) = (position?, runtime.filter(|ticks| *ticks > 0)?);
    #[expect(
        clippy::cast_precision_loss,
        reason = "ticks of a video are far below 2^52"
    )]
    let percent = position as f64 / runtime as f64 * 100.0;
    Some(percent.clamp(0.0, 100.0))
}

/// The request's `TranscodeReasons` (names, comma separated); unknown
/// names are left out.
fn reasons(names: Option<&str>) -> Vec<TranscodeReason> {
    let mut reasons = Vec::new();
    for name in names.unwrap_or_default().split(',') {
        let name = serde_json::Value::String(name.trim().to_owned());
        if let Ok(reason) = serde_json::from_value::<TranscodeReason>(name) {
            reasons.push(reason);
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_read_by_name() {
        assert_eq!(
            reasons(Some(
                "ContainerBitrateExceedsLimit, VideoCodecNotSupported,Nonsense"
            )),
            vec![
                TranscodeReason::ContainerBitrateExceedsLimit,
                TranscodeReason::VideoCodecNotSupported
            ]
        );
        assert!(reasons(None).is_empty());
    }

    #[test]
    fn summaries_are_kept_for_a_bounded_number_of_devices() {
        use foxden_core::ItemId;
        use foxden_media::EncodingRequest;
        use foxden_media::MediaSource;
        use foxden_media::encoding_job::EncoderOptions;
        use foxden_media::encoding_job::TranscodePermissions;
        use foxden_media::transcoding_job::TranscodingJobKind;
        use uuid::Uuid;

        let summaries = TranscodeSummaries::new();
        for index in 0..MAX_SUMMARIES + 10 {
            let mut request = EncodingRequest::new(ItemId::from_uuid(Uuid::from_u128(1)));
            request.device_id = Some(format!("device-{index}"));
            let job = EncodingJob::new(
                request,
                MediaSource::new("m".to_owned()),
                false,
                TranscodingJobKind::Progressive,
                "mp3",
                TranscodePermissions {
                    video: true,
                    audio: true,
                },
                EncoderOptions::default(),
            );
            summaries.record(&ServedRequest {
                job: &job,
                backend: BackendKind::Ffmpeg,
                container: "mp3",
                position_ticks: None,
            });
        }
        assert_eq!(summaries.len(), MAX_SUMMARIES, "the oldest devices went");
    }

    #[test]
    fn completion_is_a_share_of_the_run_time() {
        assert_eq!(completion(Some(25), Some(100)), Some(25.0));
        assert_eq!(completion(Some(25), None), None);
        assert_eq!(completion(Some(200), Some(100)), Some(100.0));
    }
}
