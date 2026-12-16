//! `MainPlaylistRequest`: an HLS stream's main (variant) playlist, as
//! Jellyfin's `DynamicHlsPlaylistGenerator.CreateMainPlaylist` writes it.
//! Jellyfin cuts at keyframes only for `.mkv` files whose keyframes it
//! can read on demand (`AllowOnDemandMetadataBasedKeyframeExtractionForExtensions`);
//! here keyframes are read at scan time (ADR 0019), so any video with
//! stored keyframes is cut at them when its video is copied.

use std::fmt::Write;

use foxden_core::KeyframeData;

use crate::segment_plan::SegmentPlan;

/// What the main playlist is made from (Jellyfin's
/// `CreateMainPlaylistRequest`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MainPlaylistRequest<'request> {
    pub desired_segment_length_ms: i32,
    pub total_runtime_ticks: i64,
    /// The `SegmentContainer` asked for ("ts" when empty).
    pub segment_container: &'request str,
    /// Prepended to each segment's number ("hls1/main/").
    pub endpoint_prefix: &'request str,
    /// The request's query string with its "?", repeated on every segment
    /// URL.
    pub query_string: &'request str,
    /// The file's keyframes, when the video is copied and they are known.
    pub keyframes: Option<&'request KeyframeData>,
}

impl MainPlaylistRequest<'_> {
    /// The segments: at keyframes when known, else of equal length;
    /// `None` without a segment length or a run time.
    #[must_use]
    pub fn plan(&self) -> Option<SegmentPlan> {
        match self.keyframes {
            Some(keyframes) => Some(SegmentPlan::from_keyframes(
                keyframes,
                self.desired_segment_length_ms,
            )),
            None => {
                SegmentPlan::equal_lengths(self.desired_segment_length_ms, self.total_runtime_ticks)
            }
        }
    }

    /// The playlist text; `None` when there is no plan (Jellyfin throws).
    #[must_use]
    pub fn to_playlist(&self) -> Option<String> {
        let plan = self.plan()?;
        let extension = segment_extension(self.segment_container);
        let fmp4 = extension.eq_ignore_ascii_case(".mp4");
        let seconds = plan.seconds();
        let longest = seconds.iter().copied().fold(f64::MIN, f64::max);
        let mut text = String::with_capacity(128 + 96 * seconds.len());
        text.push_str("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n");
        let _ = writeln!(text, "#EXT-X-VERSION:{}", if fmp4 { 7 } else { 3 });
        let _ = writeln!(text, "#EXT-X-TARGETDURATION:{}", longest.ceil());
        text.push_str("#EXT-X-MEDIA-SEQUENCE:0\n");
        let prefix = self.endpoint_prefix;
        let query = self.query_string;
        if fmp4 {
            // The init segment, with only the fMP4 headers.
            let _ = writeln!(
                text,
                "#EXT-X-MAP:URI=\"{prefix}-1{extension}{query}&runtimeTicks=0&actualSegmentLengthTicks=0\""
            );
        }
        let mut runtime_ticks = 0_i64;
        for (index, length_seconds) in seconds.iter().enumerate() {
            // Convert.ToInt64(length * TicksPerSecond): back to whole ticks.
            #[expect(clippy::cast_possible_truncation, reason = "a segment's ticks fit")]
            let length_ticks = (length_seconds * 1e7).round_ties_even() as i64;
            let _ = writeln!(text, "#EXTINF:{length_seconds:.6}, nodesc");
            let _ = writeln!(
                text,
                "{prefix}{index}{extension}{query}&runtimeTicks={runtime_ticks}&actualSegmentLengthTicks={length_ticks}"
            );
            runtime_ticks += length_ticks;
        }
        text.push_str("#EXT-X-ENDLIST\n");
        Some(text)
    }
}

/// The segment file extension for a segment container
/// (`EncodingHelper.GetSegmentFileExtension`).
#[must_use]
pub fn segment_extension(segment_container: &str) -> String {
    if segment_container.trim().is_empty() {
        ".ts".to_owned()
    } else {
        format!(".{segment_container}")
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::KeyframeData;

    use super::MainPlaylistRequest;

    fn request<'test>(
        segment_container: &'test str,
        keyframes: Option<&'test KeyframeData>,
    ) -> MainPlaylistRequest<'test> {
        MainPlaylistRequest {
            desired_segment_length_ms: 6000,
            total_runtime_ticks: 130_000_000,
            segment_container,
            endpoint_prefix: "hls1/main/",
            query_string: "?DeviceId=d&MediaSourceId=m",
            keyframes,
        }
    }

    #[test]
    fn equal_segments_in_transport_stream() {
        let text = request("ts", None).to_playlist().expect("playlist");
        assert_eq!(
            text,
            "#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:6\n\
             #EXT-X-MEDIA-SEQUENCE:0\n\
             #EXTINF:6.000000, nodesc\n\
             hls1/main/0.ts?DeviceId=d&MediaSourceId=m&runtimeTicks=0&actualSegmentLengthTicks=60000000\n\
             #EXTINF:6.000000, nodesc\n\
             hls1/main/1.ts?DeviceId=d&MediaSourceId=m&runtimeTicks=60000000&actualSegmentLengthTicks=60000000\n\
             #EXTINF:1.000000, nodesc\n\
             hls1/main/2.ts?DeviceId=d&MediaSourceId=m&runtimeTicks=120000000&actualSegmentLengthTicks=10000000\n\
             #EXT-X-ENDLIST\n"
        );
    }

    /// Cut at 7 s (the first keyframe past 6 s), then at 12.427 s (past
    /// the grid's 12 s), not at a fixed step after each cut.
    #[test]
    fn keyframe_segments_in_fmp4() {
        let keyframes =
            KeyframeData::new(130_000_000, vec![0, 70_000_000, 124_270_000]).expect("keyframes");
        let text = request("mp4", Some(&keyframes))
            .to_playlist()
            .expect("playlist");
        let expected = [
            "#EXTM3U",
            "#EXT-X-PLAYLIST-TYPE:VOD",
            "#EXT-X-VERSION:7",
            "#EXT-X-TARGETDURATION:7",
            "#EXT-X-MEDIA-SEQUENCE:0",
            "#EXT-X-MAP:URI=\"hls1/main/-1.mp4?DeviceId=d&MediaSourceId=m&runtimeTicks=0&actualSegmentLengthTicks=0\"",
            "#EXTINF:7.000000, nodesc",
            "hls1/main/0.mp4?DeviceId=d&MediaSourceId=m&runtimeTicks=0&actualSegmentLengthTicks=70000000",
            "#EXTINF:5.427000, nodesc",
            "hls1/main/1.mp4?DeviceId=d&MediaSourceId=m&runtimeTicks=70000000&actualSegmentLengthTicks=54270000",
            "#EXTINF:0.573000, nodesc",
            "hls1/main/2.mp4?DeviceId=d&MediaSourceId=m&runtimeTicks=124270000&actualSegmentLengthTicks=5730000",
            "#EXT-X-ENDLIST",
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn no_playlist_without_a_run_time() {
        let mut empty = request("", None);
        empty.total_runtime_ticks = 0;
        assert_eq!(empty.to_playlist(), None);
    }
}
