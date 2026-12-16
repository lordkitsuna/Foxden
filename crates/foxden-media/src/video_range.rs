//! A video stream's dynamic range (`MediaStream.GetVideoColorRange`).

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

use crate::device_profile::VideoRangeType;

/// `VideoRange`: SDR or HDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoRange {
    Unknown,
    Sdr,
    Hdr,
}

impl VideoRange {
    /// Jellyfin's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Sdr => "SDR",
            Self::Hdr => "HDR",
        }
    }
}

/// The range and range type of `stream`; `Unknown` for streams that are
/// not video. Dolby Vision is recognised by its configuration record or a
/// Dolby Vision codec tag, HDR10 and HLG by the transfer function.
#[must_use]
pub fn video_color_range(stream: &MediaStream) -> (VideoRange, VideoRangeType) {
    if stream.kind != MediaStreamType::Video {
        return (VideoRange::Unknown, VideoRangeType::Unknown);
    }
    let video = &stream.video;
    let hdr10_plus = video.hdr10_plus_present == Some(true);
    let dovi = video.dolby_vision;
    let dovi_profile = dovi.map(|config| config.profile);
    let compatibility = dovi.map(|config| config.bl_signal_compatibility_id);
    let flagged = dovi.is_some_and(|config| {
        config.rpu_present == 1
            && config.bl_present == 1
            && matches!(config.bl_signal_compatibility_id, 0 | 1 | 2 | 4 | 6)
    });
    let tagged = stream.codec_tag.as_deref().is_some_and(|tag| {
        ["dovi", "dvh1", "dvhe", "dav1"]
            .iter()
            .any(|dovi_tag| tag.eq_ignore_ascii_case(dovi_tag))
    });
    if (flagged && matches!(dovi_profile, Some(5 | 7 | 8 | 10))) || tagged {
        let range = dolby_vision_range(dovi_profile, compatibility);
        return match (hdr10_plus, range.1) {
            (true, VideoRangeType::DoviWithHdr10) => {
                (VideoRange::Hdr, VideoRangeType::DoviWithHdr10Plus)
            }
            (true, VideoRangeType::DoviWithEl) => {
                (VideoRange::Hdr, VideoRangeType::DoviWithElHdr10Plus)
            }
            _ => range,
        };
    }
    let transfer = video.color_transfer.as_deref().unwrap_or_default();
    if transfer.eq_ignore_ascii_case("smpte2084") {
        let kind = if hdr10_plus {
            VideoRangeType::Hdr10Plus
        } else {
            VideoRangeType::Hdr10
        };
        return (VideoRange::Hdr, kind);
    }
    if transfer.eq_ignore_ascii_case("arib-std-b67") {
        return (VideoRange::Hdr, VideoRangeType::Hlg);
    }
    (VideoRange::Sdr, VideoRangeType::Sdr)
}

/// The Dolby Vision range of a profile and base layer compatibility id;
/// combinations outside Dolby's specification are `DOVIInvalid`.
fn dolby_vision_range(
    profile: Option<i32>,
    compatibility: Option<i32>,
) -> (VideoRange, VideoRangeType) {
    let hdr = |kind| (VideoRange::Hdr, kind);
    match (profile, compatibility) {
        (Some(5), _) | (Some(10), Some(0)) => hdr(VideoRangeType::Dovi),
        (Some(7), _) => hdr(VideoRangeType::DoviWithEl),
        (Some(8 | 10), Some(1)) => hdr(VideoRangeType::DoviWithHdr10),
        (Some(8 | 10), Some(4)) => hdr(VideoRangeType::DoviWithHlg),
        (Some(8 | 10), Some(2)) => (VideoRange::Sdr, VideoRangeType::DoviWithSdr),
        (Some(8 | 10), _) => hdr(VideoRangeType::DoviInvalid),
        _ => (VideoRange::Sdr, VideoRangeType::Sdr),
    }
}

/// `ReferenceFrameRate`: the average frame rate, or the real one when the
/// average reads 1000 fps or more (a known misreading).
#[must_use]
pub fn reference_frame_rate(stream: &MediaStream) -> Option<f32> {
    match stream.video.average_frame_rate {
        Some(average) if average < 1000.0 => Some(average),
        _ => stream.video.real_frame_rate,
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::DolbyVisionConfig;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::VideoRange;
    use crate::device_profile::VideoRangeType;

    fn video() -> MediaStream {
        MediaStream::new(0, MediaStreamType::Video)
    }

    fn dovi(profile: i32, compatibility: i32) -> MediaStream {
        let mut stream = video();
        stream.video.dolby_vision = Some(DolbyVisionConfig {
            profile,
            bl_signal_compatibility_id: compatibility,
            rpu_present: 1,
            bl_present: 1,
            ..DolbyVisionConfig::default()
        });
        stream
    }

    #[test]
    fn transfer_functions() {
        assert_eq!(
            super::video_color_range(&MediaStream::new(1, MediaStreamType::Audio)),
            (VideoRange::Unknown, VideoRangeType::Unknown)
        );
        assert_eq!(
            super::video_color_range(&video()),
            (VideoRange::Sdr, VideoRangeType::Sdr)
        );
        let mut hdr = video();
        hdr.video.color_transfer = Some("SMPTE2084".to_owned());
        assert_eq!(
            super::video_color_range(&hdr),
            (VideoRange::Hdr, VideoRangeType::Hdr10)
        );
        hdr.video.hdr10_plus_present = Some(true);
        assert_eq!(super::video_color_range(&hdr).1, VideoRangeType::Hdr10Plus);
        let mut hlg = video();
        hlg.video.color_transfer = Some("arib-std-b67".to_owned());
        assert_eq!(
            super::video_color_range(&hlg),
            (VideoRange::Hdr, VideoRangeType::Hlg)
        );
    }

    #[test]
    fn dolby_vision() {
        assert_eq!(
            super::video_color_range(&dovi(5, 0)).1,
            VideoRangeType::Dovi
        );
        assert_eq!(
            super::video_color_range(&dovi(7, 6)).1,
            VideoRangeType::DoviWithEl
        );
        assert_eq!(
            super::video_color_range(&dovi(8, 1)).1,
            VideoRangeType::DoviWithHdr10
        );
        assert_eq!(
            super::video_color_range(&dovi(8, 4)).1,
            VideoRangeType::DoviWithHlg
        );
        assert_eq!(
            super::video_color_range(&dovi(8, 2)),
            (VideoRange::Sdr, VideoRangeType::DoviWithSdr)
        );
        assert_eq!(
            super::video_color_range(&dovi(8, 6)).1,
            VideoRangeType::DoviInvalid
        );
        assert_eq!(
            super::video_color_range(&dovi(10, 0)).1,
            VideoRangeType::Dovi
        );
        assert_eq!(
            super::video_color_range(&dovi(10, 6)).1,
            VideoRangeType::DoviInvalid
        );
        let mut plus = dovi(8, 1);
        plus.video.hdr10_plus_present = Some(true);
        assert_eq!(
            super::video_color_range(&plus).1,
            VideoRangeType::DoviWithHdr10Plus
        );
        let mut el_plus = dovi(7, 6);
        el_plus.video.hdr10_plus_present = Some(true);
        assert_eq!(
            super::video_color_range(&el_plus).1,
            VideoRangeType::DoviWithElHdr10Plus
        );
    }

    #[test]
    fn dolby_vision_needs_a_known_profile_or_tag() {
        let mut no_rpu = dovi(8, 1);
        if let Some(config) = &mut no_rpu.video.dolby_vision {
            config.rpu_present = 0;
        }
        no_rpu.video.color_transfer = Some("smpte2084".to_owned());
        assert_eq!(
            super::video_color_range(&no_rpu).1,
            VideoRangeType::Hdr10,
            "flags not set"
        );
        assert_eq!(
            super::video_color_range(&dovi(4, 1)).1,
            VideoRangeType::Sdr,
            "profile 4"
        );
        let mut tagged = video();
        tagged.codec_tag = Some("DVHE".to_owned());
        assert_eq!(
            super::video_color_range(&tagged),
            (VideoRange::Sdr, VideoRangeType::Sdr),
            "a tag without a record"
        );
        let mut tagged_eight = dovi(8, 1);
        if let Some(config) = &mut tagged_eight.video.dolby_vision {
            config.rpu_present = 0;
        }
        tagged_eight.codec_tag = Some("dvh1".to_owned());
        assert_eq!(
            super::video_color_range(&tagged_eight).1,
            VideoRangeType::DoviWithHdr10
        );
    }

    #[test]
    fn frame_rates() {
        let mut stream = video();
        stream.video.real_frame_rate = Some(24.0);
        assert_eq!(super::reference_frame_rate(&stream), Some(24.0));
        stream.video.average_frame_rate = Some(23.976);
        assert_eq!(super::reference_frame_rate(&stream), Some(23.976));
        stream.video.average_frame_rate = Some(1000.0);
        assert_eq!(super::reference_frame_rate(&stream), Some(24.0));
    }
}
