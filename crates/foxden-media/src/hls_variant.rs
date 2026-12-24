//! `HlsVariant`: the segmenting of one HLS variant stream: its segment
//! length (`StreamState.SegmentLength`), its main playlist
//! (`GetVariantPlaylistInternal`) and the segment plan its segment
//! requests are cut by. The playlist and the segments come from the same
//! inputs, so they line up.

use std::ops::RangeInclusive;

use foxden_core::KeyframeData;

use crate::encoding_job::EncodingJob;
use crate::main_playlist;
use crate::main_playlist::MainPlaylistRequest;
use crate::segment_plan;
use crate::segment_plan::SegmentPlan;

/// User agents of Apple devices, which get 6 second segments.
const APPLE_AGENTS: [&str; 5] = ["AppleTV", "cfnetwork", "ipad", "iphone", "ipod"];

/// The segment lengths a request may ask for, in seconds; others are
/// clamped into the range. Jellyfin takes any length, but segments are
/// cut in memory (`RemuxSource::read_window`): `segmentLength=2147483647`
/// would make the whole file one segment, held at once. jellyfin-web
/// asks 1 (its "limit segment length" setting), the defaults are 3 and 6,
/// and our subtitle playlists use 30.
pub const SEGMENT_LENGTHS: RangeInclusive<i32> = 1..=30;

/// The prefix of segment URLs in the main playlist.
pub const SEGMENT_PREFIX: &str = "hls1/main/";

/// One variant stream of a job.
#[derive(Debug, Clone, Copy)]
pub struct HlsVariant<'job> {
    pub job: &'job EncodingJob,
    /// The stored keyframes of the source, if any.
    pub keyframes: Option<&'job KeyframeData>,
    /// The request's `User-Agent`.
    pub user_agent: &'job str,
}

impl<'job> HlsVariant<'job> {
    /// `StreamState.SegmentLength` in seconds: the request's (clamped into
    /// [`SEGMENT_LENGTHS`]), else 6 for copied video (3 for a source
    /// without a runtime, but 6 on Apple devices), else 3.
    #[must_use]
    pub fn segment_length_seconds(&self) -> i32 {
        let job = self.job;
        if let Some(length) = job.request.segment_length {
            return length.clamp(*SEGMENT_LENGTHS.start(), *SEGMENT_LENGTHS.end());
        }
        if !job.copies_video() {
            return 3;
        }
        let is_apple = APPLE_AGENTS.iter().any(|agent| {
            self.user_agent
                .to_ascii_lowercase()
                .contains(&agent.to_ascii_lowercase())
        });
        if is_apple || job.media_source.run_time_ticks.is_some() {
            6
        } else {
            3
        }
    }

    /// The main playlist request; `query_string` is the request's, with
    /// its `?`.
    #[must_use]
    pub fn main_playlist(&self, query_string: &'job str) -> MainPlaylistRequest<'job> {
        let job = self.job;
        let copies_video = job.copies_video();
        MainPlaylistRequest {
            desired_segment_length_ms: segment_plan::segment_length_ms(
                self.segment_length_seconds(),
                job.target_framerate().map(f64::from),
                copies_video,
            ),
            total_runtime_ticks: job.media_source.run_time_ticks.unwrap_or(0),
            segment_container: job.request.segment_container.as_deref().unwrap_or_default(),
            endpoint_prefix: SEGMENT_PREFIX,
            query_string,
            keyframes: self.keyframes.filter(|_| copies_video),
        }
    }

    /// The segment plan; `None` without a segment length or a runtime.
    #[must_use]
    pub fn plan(&self) -> Option<SegmentPlan> {
        self.main_playlist("").plan()
    }

    /// Whether segments are fMP4 (segment container "mp4"), else MPEG-TS.
    #[must_use]
    pub fn is_fmp4(&self) -> bool {
        let container = self
            .job
            .request
            .segment_container
            .as_deref()
            .unwrap_or_default();
        main_playlist::segment_extension(container).eq_ignore_ascii_case(".mp4")
    }
}

#[cfg(test)]
mod tests {
    use crate::transcoding_job::TranscodingJobKind;
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::HlsVariant;
    use crate::encoding_job::EncoderOptions;
    use crate::encoding_job::EncodingJob;
    use crate::encoding_job::TranscodePermissions;
    use crate::encoding_request::EncodingRequest;
    use crate::media_source::MediaSource;

    fn job(video_codecs: &str, runtime: Option<i64>, segment_length: Option<i32>) -> EncodingJob {
        let mut source = MediaSource::new("m".to_owned());
        source.container = Some("mkv".to_owned());
        source.run_time_ticks = runtime;
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = Some("h264".to_owned());
        video.video.average_frame_rate = Some(23.976);
        source.streams = vec![video];
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        request.video_codec = Some(video_codecs.to_owned());
        request.segment_length = segment_length;
        let permissions = TranscodePermissions {
            video: true,
            audio: true,
        };
        EncodingJob::new(
            request,
            source,
            true,
            TranscodingJobKind::Hls,
            "m3u8",
            permissions,
            EncoderOptions::default(),
        )
    }

    fn length(job: &EncodingJob, user_agent: &str) -> i32 {
        HlsVariant {
            job,
            keyframes: None,
            user_agent,
        }
        .segment_length_seconds()
    }

    #[test]
    fn segment_lengths() {
        let copy = job("h264", Some(600_000_000), None);
        assert!(copy.copies_video(), "{copy:?}");
        assert_eq!(length(&copy, "Mozilla/5.0"), 6);
        let live = job("h264", None, None);
        assert_eq!(length(&live, "Mozilla/5.0"), 3, "no runtime");
        assert_eq!(length(&live, "AppleCoreMedia (iPhone)"), 6, "Apple");
        let encode = job("hevc", Some(600_000_000), None);
        assert!(!encode.copies_video(), "{encode:?}");
        assert_eq!(length(&encode, "Mozilla/5.0"), 3);
        let asked = job("h264", Some(600_000_000), Some(4));
        assert_eq!(length(&asked, "AppleTV"), 4, "the request's");
        for (asked, used) in [
            (1, 1),
            (3, 3),
            (6, 6),
            (30, 30),
            (31, 30),
            (i32::MAX, 30),
            (0, 1),
            (-5, 1),
            (i32::MIN, 1),
        ] {
            let job = job("h264", Some(600_000_000), Some(asked));
            assert_eq!(length(&job, "Mozilla/5.0"), used, "segmentLength={asked}");
        }
        let huge = job("h264", Some(600_000_000), Some(i32::MAX));
        let variant = HlsVariant {
            job: &huge,
            keyframes: None,
            user_agent: "",
        };
        let plan = variant.plan().expect("a runtime");
        assert_eq!(plan.lengths().len(), 2, "60 s in 30 s segments, not one");
        let variant = HlsVariant {
            job: &copy,
            keyframes: None,
            user_agent: "",
        };
        let plan = variant.plan().expect("a runtime");
        assert_eq!(plan.lengths().len(), 10, "60 s in 6 s segments");
        assert!(!variant.is_fmp4(), "MPEG-TS by default");
    }
}
