//! ADR 0019 layer 3, audio-only work when the video fits: a transcode
//! whose reasons name no video problem keeps the video for copying.
//! Jellyfin's transcode asks only for the transcoding profile's video
//! codecs, and its transcoder copies the video only when the source codec
//! is among them (`EncodingHelper.CanStreamCopyVideo`), so a device that
//! direct-plays HEVC but transcodes to H.264 gets its HEVC video
//! re-encoded because of a TrueHD track. The layer puts the source codec
//! first when the output container carries it. A bolder decision: the
//! device may not take that codec in a stream (safe retry).

use crate::PlayMethod;
use crate::StreamInfo;
use crate::transcode_reasons::TranscodeReasons;

/// The layer's name in decision records.
pub const LAYER: &str = "VideoCopy";

/// The video codecs each output container carries.
fn carried(container: &str) -> &'static [&'static str] {
    match container.to_ascii_lowercase().as_str() {
        "ts" | "mpegts" => &["h264", "hevc"],
        "mp4" => &["h264", "hevc", "vp9", "av1"],
        _ => &[],
    }
}

/// The source codec to copy, and the safe retry's characteristic:
/// `container:codec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoCopy {
    pub codec: String,
    pub characteristic: String,
}

/// Whether the decision re-encodes a video it could copy.
#[must_use]
pub fn candidate(info: &StreamInfo<'_>) -> Option<VideoCopy> {
    let reasons = info.transcode_reasons;
    let video_fits = !reasons.intersects(TranscodeReasons::VIDEO)
        && !reasons.intersects(TranscodeReasons::ContainerBitrateExceedsLimit);
    if info.play_method != PlayMethod::Transcode || !video_fits {
        return None;
    }
    let codec = info
        .media_source
        .video_stream()?
        .codec
        .as_deref()?
        .to_ascii_lowercase();
    let listed = info
        .video_codecs
        .iter()
        .any(|listed| listed.eq_ignore_ascii_case(&codec));
    let container = info.container.as_deref()?.to_ascii_lowercase();
    if listed || !carried(&container).contains(&codec.as_str()) {
        return None;
    }
    let characteristic = format!("{container}:{codec}");
    Some(VideoCopy {
        codec,
        characteristic,
    })
}

/// Asks for the source codec first, so the transcoder copies the video.
pub fn apply(info: &mut StreamInfo<'_>, copy: &VideoCopy) {
    info.video_codecs.insert(0, copy.codec.clone());
}

#[cfg(test)]
mod tests {
    use crate::PlayMethod;
    use crate::StreamInfo;
    use crate::device_profile::ProfileType;
    use crate::media_source::MediaSource;
    use crate::transcode_reasons::TranscodeReasons;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    fn source(codec: &str) -> MediaSource {
        let mut source = MediaSource::new("a".to_owned());
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = Some(codec.to_owned());
        source.streams = vec![video];
        source
    }

    fn transcode<'s>(
        source: &'s MediaSource,
        reasons: TranscodeReasons,
        container: &str,
    ) -> StreamInfo<'s> {
        let mut info = StreamInfo::new(source, ProfileType::Video);
        info.play_method = PlayMethod::Transcode;
        info.transcode_reasons = reasons;
        info.container = Some(container.to_owned());
        info.video_codecs = vec!["h264".to_owned()];
        info
    }

    #[test]
    fn copies_a_fitting_video() {
        let hevc = source("HEVC");
        let mut info = transcode(&hevc, TranscodeReasons::AudioCodecNotSupported, "ts");
        let copy = super::candidate(&info).expect("a copy");
        assert_eq!(copy.characteristic, "ts:hevc");
        super::apply(&mut info, &copy);
        assert_eq!(info.video_codecs, ["hevc", "h264"]);
        let audio_and_container =
            TranscodeReasons::AudioChannelsNotSupported | TranscodeReasons::ContainerNotSupported;
        assert!(super::candidate(&transcode(&hevc, audio_and_container, "mp4")).is_some());
    }

    #[test]
    fn leaves_the_rest() {
        let hevc = source("hevc");
        let audio = TranscodeReasons::AudioCodecNotSupported;
        let video = audio | TranscodeReasons::VideoLevelNotSupported;
        assert_eq!(
            super::candidate(&transcode(&hevc, video, "ts")),
            None,
            "the video does not fit"
        );
        let bitrate = audio | TranscodeReasons::ContainerBitrateExceedsLimit;
        assert_eq!(
            super::candidate(&transcode(&hevc, bitrate, "ts")),
            None,
            "over the bitrate limit"
        );
        assert_eq!(
            super::candidate(&transcode(&hevc, audio, "mkv")),
            None,
            "an unknown container"
        );
        let vp9 = source("vp9");
        assert_eq!(
            super::candidate(&transcode(&vp9, audio, "ts")),
            None,
            "MPEG-TS cannot carry VP9"
        );
        assert!(super::candidate(&transcode(&vp9, audio, "mp4")).is_some());
        let h264 = source("h264");
        assert_eq!(
            super::candidate(&transcode(&h264, audio, "ts")),
            None,
            "already listed"
        );
        let mut direct = transcode(&hevc, audio, "ts");
        direct.play_method = PlayMethod::DirectPlay;
        assert_eq!(super::candidate(&direct), None);
        let no_video = MediaSource::new("b".to_owned());
        assert_eq!(super::candidate(&transcode(&no_video, audio, "ts")), None);
    }
}
