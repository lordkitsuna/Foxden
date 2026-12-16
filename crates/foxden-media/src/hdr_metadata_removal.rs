//! `HdrMetadataRemoval`: the dynamic HDR metadata a video copy must drop
//! for the client (`ShouldRemoveDynamicHdrMetadata`), whether the ffmpeg
//! found can drop it (`CanEncoderRemoveDynamicHdrMetadata`), and the
//! bitstream filter that does (`GetBitStreamArgs`).

use foxden_core::MediaStream;

use crate::bitstream_options::BitstreamOption;
use crate::bitstream_options::BitstreamOptions;
use crate::device_profile::VideoRangeType;
use crate::encoding_request::EncodingRequest;
use crate::video_range;
use crate::video_range::VideoRange;

/// `DynamicHdrMetadataRemovalPlan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrMetadataRemoval {
    None,
    /// The Dolby Vision RPU (and enhancement layer).
    Dovi,
    Hdr10Plus,
}

/// What a stream's codec is, as Jellyfin's `IsH265` and `IsAv1` see it.
fn is_hevc(stream: &MediaStream) -> bool {
    let codec = stream
        .codec
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    codec.contains("265") || codec.contains("hevc")
}

fn is_av1(stream: &MediaStream) -> bool {
    let codec = stream
        .codec
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    codec.contains("av1")
}

impl HdrMetadataRemoval {
    /// `ShouldRemoveDynamicHdrMetadata` for `stream` copied for
    /// `request` (assuming the range checks have passed).
    #[must_use]
    pub fn plan(request: &EncodingRequest, stream: &MediaStream) -> Self {
        let (range, range_type) = video_range::video_color_range(stream);
        if range != VideoRange::Hdr {
            return Self::None;
        }
        let requested = request.requested_range_types(stream.codec.as_deref().unwrap_or_default());
        if requested.is_empty() {
            return Self::None;
        }
        let has = |kind: VideoRangeType| {
            requested
                .iter()
                .any(|known| known.eq_ignore_ascii_case(kind.as_str()))
        };
        let mut remove_hdr10_plus = false;
        let mut remove_dovi = !has(VideoRangeType::DoviWithEl)
            && has(VideoRangeType::Hdr10)
            && range_type == VideoRangeType::DoviWithEl;
        remove_dovi |= has(VideoRangeType::Dovi) && range_type == VideoRangeType::DoviInvalid;
        if range_type == VideoRangeType::DoviWithElHdr10Plus {
            remove_hdr10_plus =
                has(VideoRangeType::DoviWithEl) && !has(VideoRangeType::DoviWithElHdr10Plus);
            remove_dovi |= !remove_hdr10_plus;
        }
        if remove_dovi {
            return Self::Dovi;
        }
        remove_hdr10_plus |=
            has(VideoRangeType::Dovi) && range_type == VideoRangeType::DoviWithHdr10Plus;
        if remove_hdr10_plus {
            Self::Hdr10Plus
        } else {
            Self::None
        }
    }

    /// `CanEncoderRemoveDynamicHdrMetadata`: whether ffmpeg's `options`
    /// can carry out the plan on `stream`.
    #[must_use]
    pub fn possible(self, stream: &MediaStream, options: BitstreamOptions) -> bool {
        match self {
            Self::None => true,
            Self::Dovi => {
                options.contains(BitstreamOption::DoviRpuStrip)
                    || (is_hevc(stream)
                        && options.contains(BitstreamOption::HevcMetadataRemoveDovi))
                    || (is_av1(stream) && options.contains(BitstreamOption::Av1MetadataRemoveDovi))
            }
            Self::Hdr10Plus => {
                (is_hevc(stream) && options.contains(BitstreamOption::HevcMetadataRemoveHdr10Plus))
                    || (is_av1(stream)
                        && options.contains(BitstreamOption::Av1MetadataRemoveHdr10Plus))
            }
        }
    }

    /// The bitstream filter that carries out the plan on `stream`
    /// (`GetBitStreamArgs`' removal part).
    #[must_use]
    pub fn filter(self, stream: &MediaStream, options: BitstreamOptions) -> Option<&'static str> {
        let hevc = is_hevc(stream);
        if !hevc && !is_av1(stream) {
            return None;
        }
        match self {
            Self::None => None,
            Self::Dovi if hevc && options.contains(BitstreamOption::HevcMetadataRemoveDovi) => {
                Some("hevc_metadata=remove_dovi=1")
            }
            Self::Dovi if !hevc && options.contains(BitstreamOption::Av1MetadataRemoveDovi) => {
                Some("av1_metadata=remove_dovi=1")
            }
            Self::Dovi => Some("dovi_rpu=strip=1"),
            Self::Hdr10Plus if hevc => Some("hevc_metadata=remove_hdr10plus=1"),
            Self::Hdr10Plus => Some("av1_metadata=remove_hdr10plus=1"),
        }
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::HdrMetadataRemoval;
    use crate::bitstream_options::BitstreamOption;
    use crate::bitstream_options::BitstreamOptions;
    use crate::encoding_request::EncodingRequest;

    /// An HEVC Dolby Vision stream of `profile` with an enhancement layer
    /// or HDR10+ as asked.
    fn dovi(profile: i32, compatibility: i32, el: bool, hdr10_plus: bool) -> MediaStream {
        let mut stream = MediaStream::new(0, MediaStreamType::Video);
        stream.codec = Some("hevc".to_owned());
        stream.video.color_transfer = Some("smpte2084".to_owned());
        stream.video.color_primaries = Some("bt2020".to_owned());
        stream.video.hdr10_plus_present = Some(hdr10_plus);
        stream.video.dolby_vision = Some(foxden_core::DolbyVisionConfig {
            profile,
            level: 6,
            rpu_present: 1,
            el_present: i32::from(el),
            bl_present: 1,
            bl_signal_compatibility_id: compatibility,
            ..foxden_core::DolbyVisionConfig::default()
        });
        stream
    }

    fn request(range_types: &str) -> EncodingRequest {
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        request.video_codec = Some("hevc".to_owned());
        request.video_range_type = Some(range_types.to_owned());
        request
    }

    #[test]
    fn plans() {
        let el = dovi(7, 6, true, false);
        assert_eq!(
            HdrMetadataRemoval::plan(&request("SDR,HDR10"), &el),
            HdrMetadataRemoval::Dovi,
            "an HDR10 player"
        );
        assert_eq!(
            HdrMetadataRemoval::plan(&request("SDR,HDR10,DOVIWithEL"), &el),
            HdrMetadataRemoval::None,
            "an EL player"
        );
        let hdr10_plus = dovi(8, 1, false, true);
        assert_eq!(
            HdrMetadataRemoval::plan(&request("HDR10,DOVI"), &hdr10_plus),
            HdrMetadataRemoval::Hdr10Plus,
            "a Dolby Vision player drops HDR10+"
        );
        assert_eq!(
            HdrMetadataRemoval::plan(&request(""), &el),
            HdrMetadataRemoval::None,
            "nothing requested"
        );
        assert_eq!(
            HdrMetadataRemoval::plan(&request("HDR10"), &dovi(8, 1, false, false)),
            HdrMetadataRemoval::None,
            "HDR10 fallback"
        );
    }

    #[test]
    fn filters_by_capability() {
        let stream = dovi(7, 6, true, false);
        let all = BitstreamOptions::all();
        assert_eq!(
            HdrMetadataRemoval::Dovi.filter(&stream, all),
            Some("hevc_metadata=remove_dovi=1")
        );
        let strip = BitstreamOptions::from_options(&[BitstreamOption::DoviRpuStrip]);
        assert_eq!(
            HdrMetadataRemoval::Dovi.filter(&stream, strip),
            Some("dovi_rpu=strip=1")
        );
        assert!(HdrMetadataRemoval::Dovi.possible(&stream, strip));
        assert!(!HdrMetadataRemoval::Dovi.possible(&stream, BitstreamOptions::default()));
        assert!(
            !HdrMetadataRemoval::Hdr10Plus.possible(&stream, strip),
            "only hevc_metadata drops HDR10+"
        );
        let mut h264 = stream;
        h264.codec = Some("h264".to_owned());
        assert_eq!(HdrMetadataRemoval::Dovi.filter(&h264, all), None);
    }
}
