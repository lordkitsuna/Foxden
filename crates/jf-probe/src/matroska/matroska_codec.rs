//! `MatroskaCodec`: a track's codec and codec tag from its `CodecID` and,
//! for VfW/ACM compatibility tracks, its private data
//! (`ff_mkv_codec_tags`, `mkv_parse_video_codec`, `mka_parse_audio_codec`).

use crate::CodecName;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::matroska_track::TYPE_VIDEO;

/// `ff_mkv_codec_tags`: the first entry whose id is a prefix of the
/// track's `CodecID` wins, so the order matters.
const CODEC_IDS: &[(&str, CodecName)] = &[
    ("A_AAC", codec_names::AAC),
    ("A_AC3", codec_names::AC3),
    ("A_ALAC", codec_names::ALAC),
    ("A_DTS", codec_names::DTS),
    ("A_EAC3", codec_names::EAC3),
    ("A_FLAC", codec_names::FLAC),
    ("A_MLP", codec_names::MLP),
    ("A_MPEG/L2", codec_names::MP2),
    ("A_MPEG/L1", codec_names::MP1),
    ("A_MPEG/L3", codec_names::MP3),
    ("A_OPUS", codec_names::OPUS),
    ("A_PCM/FLOAT/IEEE", codec_names::PCM_F32LE),
    ("A_PCM/INT/BIG", codec_names::PCM_S16BE),
    ("A_PCM/INT/LIT", codec_names::PCM_S16LE),
    ("A_QUICKTIME/QDMC", codec_names::QDMC),
    ("A_QUICKTIME/QDM2", codec_names::QDM2),
    ("A_REAL/14_4", codec_names::RA_144),
    ("A_REAL/28_8", codec_names::RA_288),
    ("A_REAL/ATRC", codec_names::ATRAC3),
    ("A_REAL/COOK", codec_names::COOK),
    ("A_REAL/SIPR", codec_names::SIPR),
    ("A_TRUEHD", codec_names::TRUEHD),
    ("A_TTA1", codec_names::TTA),
    ("A_VORBIS", codec_names::VORBIS),
    ("A_WAVPACK4", codec_names::WAVPACK),
    ("D_WEBVTT/SUBTITLES", codec_names::WEBVTT),
    ("D_WEBVTT/CAPTIONS", codec_names::WEBVTT),
    ("D_WEBVTT/DESCRIPTIONS", codec_names::WEBVTT),
    ("D_WEBVTT/METADATA", codec_names::WEBVTT),
    ("S_TEXT/UTF8", codec_names::SUBRIP),
    ("S_TEXT/ASCII", codec_names::TEXT),
    ("S_TEXT/ASS", codec_names::ASS),
    ("S_TEXT/SSA", codec_names::ASS),
    ("S_ASS", codec_names::ASS),
    ("S_SSA", codec_names::ASS),
    ("S_VOBSUB", codec_names::DVD_SUBTITLE),
    ("S_DVBSUB", codec_names::DVB_SUBTITLE),
    ("S_HDMV/PGS", codec_names::HDMV_PGS_SUBTITLE),
    ("S_HDMV/TEXTST", codec_names::HDMV_TEXT_SUBTITLE),
    ("S_ARIBSUB", codec_names::ARIB_CAPTION),
    ("V_AV1", codec_names::AV1),
    ("V_AVS2", codec_names::AVS2),
    ("V_AVS3", codec_names::AVS3),
    ("V_DIRAC", codec_names::DIRAC),
    ("V_FFV1", codec_names::FFV1),
    ("V_MJPEG", codec_names::MJPEG),
    ("V_MPEG1", codec_names::MPEG1VIDEO),
    ("V_MPEG2", codec_names::MPEG2VIDEO),
    ("V_MPEG4/ISO/ASP", codec_names::MPEG4),
    ("V_MPEG4/ISO/AP", codec_names::MPEG4),
    ("V_MPEG4/ISO/SP", codec_names::MPEG4),
    ("V_MPEG4/ISO/AVC", codec_names::H264),
    ("V_MPEGH/ISO/HEVC", codec_names::HEVC),
    ("V_MPEG4/MS/V3", codec_names::MSMPEG4V3),
    ("V_PRORES", codec_names::PRORES),
    ("V_REAL/RV10", codec_names::RV10),
    ("V_REAL/RV20", codec_names::RV20),
    ("V_REAL/RV30", codec_names::RV30),
    ("V_REAL/RV40", codec_names::RV40),
    ("V_SNOW", codec_names::SNOW),
    ("V_THEORA", codec_names::THEORA),
    ("V_UNCOMPRESSED", codec_names::RAWVIDEO),
    ("V_VP8", codec_names::VP8),
    ("V_VP9", codec_names::VP9),
];

/// VfW fourccs (`ff_codec_bmp_tags`, the common ones), compared in upper
/// case as ffmpeg does.
const BITMAP_FOURCCS: &[(&[u8; 4], CodecName)] = &[
    (b"H264", codec_names::H264),
    (b"X264", codec_names::H264),
    (b"AVC1", codec_names::H264),
    (b"DAVC", codec_names::H264),
    (b"HEVC", codec_names::HEVC),
    (b"H265", codec_names::HEVC),
    (b"X265", codec_names::HEVC),
    (b"HVC1", codec_names::HEVC),
    (b"XVID", codec_names::MPEG4),
    (b"DIVX", codec_names::MPEG4),
    (b"DX50", codec_names::MPEG4),
    (b"FMP4", codec_names::MPEG4),
    (b"MP4V", codec_names::MPEG4),
    (b"3IV2", codec_names::MPEG4),
    (b"DIV3", codec_names::MSMPEG4V3),
    (b"MP43", codec_names::MSMPEG4V3),
    (b"MJPG", codec_names::MJPEG),
    (b"WVC1", codec_names::VC1),
    (b"WMV3", codec_names::WMV3),
    (b"MPG1", codec_names::MPEG1VIDEO),
    (b"MPG2", codec_names::MPEG2VIDEO),
    (b"VP80", codec_names::VP8),
    (b"VP90", codec_names::VP9),
    (b"AV01", codec_names::AV1),
    (b"FFV1", codec_names::FFV1),
];

/// A track's codec as ffmpeg sees it before decoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MatroskaCodec {
    pub codec: Option<CodecName>,
    pub tag: CodecTag,
    /// Channels from an ACM `WAVEFORMATEX`, which win over the track's.
    pub channels: Option<u16>,
}

impl MatroskaCodec {
    /// The codec of `track`.
    #[must_use]
    pub fn of(track: &MatroskaTrack) -> Self {
        let codec_id = track.codec_id.as_deref().unwrap_or_default();
        let private = track.codec_private.as_slice();
        if codec_id == "V_MS/VFW/FOURCC" && private.len() >= 40 {
            let fourcc = [private[16], private[17], private[18], private[19]];
            return Self {
                codec: bitmap_codec(fourcc),
                tag: CodecTag::from_fourcc(fourcc),
                channels: None,
            };
        }
        if codec_id == "A_MS/ACM" && private.len() >= 14 {
            return wave_format(private);
        }
        let mut codec = CODEC_IDS
            .iter()
            .find(|(prefix, _)| codec_id.starts_with(prefix))
            .map(|(_, codec)| *codec);
        let mut tag = CodecTag::default();
        if track.kind == TYPE_VIDEO {
            if let Some(colour_space) = track.video.colour_space {
                tag = CodecTag::from_fourcc(colour_space);
            }
            if codec == Some(codec_names::PRORES) && private.len() == 4 {
                tag = CodecTag::from_fourcc([private[0], private[1], private[2], private[3]]);
            }
        }
        codec = codec.map(|codec| pcm_by_depth(codec, track.audio.bit_depth));
        Self {
            codec,
            tag,
            channels: None,
        }
    }
}

/// Matroska stores one PCM `CodecID` per byte order; the bit depth picks
/// the codec.
fn pcm_by_depth(codec: CodecName, bit_depth: u64) -> CodecName {
    match (codec.name, bit_depth) {
        ("pcm_s16be" | "pcm_s16le", 8) => codec_names::PCM_U8,
        ("pcm_s16be", 24) => codec_names::PCM_S24BE,
        ("pcm_s16be", 32) => codec_names::PCM_S32BE,
        ("pcm_s16le", 24) => codec_names::PCM_S24LE,
        ("pcm_s16le", 32) => codec_names::PCM_S32LE,
        ("pcm_f32le", 64) => codec_names::PCM_F64LE,
        _ => codec,
    }
}

fn bitmap_codec(fourcc: [u8; 4]) -> Option<CodecName> {
    let upper = fourcc.map(|byte| byte.to_ascii_uppercase());
    BITMAP_FOURCCS
        .iter()
        .find(|(known, _)| **known == upper)
        .map(|(_, codec)| *codec)
}

/// A `WAVEFORMATEX` (and `WAVEFORMATEXTENSIBLE`) header: format tag,
/// channels and bits per sample (`ff_get_wav_header`).
fn wave_format(private: &[u8]) -> MatroskaCodec {
    let format = u16::from_le_bytes([private[0], private[1]]);
    let channels = u16::from_le_bytes([private[2], private[3]]);
    let bits = u16::from_le_bytes([private[14], private[15]]);
    let tag = match private.get(24..28) {
        Some(sub_format) if format == 0xFFFE => {
            u32::from_le_bytes([sub_format[0], sub_format[1], sub_format[2], sub_format[3]])
        }
        _ => u32::from(format),
    };
    let codec = match (tag, bits) {
        (0x0001, 8) => Some(codec_names::PCM_U8),
        (0x0001, 24) => Some(codec_names::PCM_S24LE),
        (0x0001, 32) => Some(codec_names::PCM_S32LE),
        (0x0001, _) => Some(codec_names::PCM_S16LE),
        (0x0003, 64) => Some(codec_names::PCM_F64LE),
        (0x0003, _) => Some(codec_names::PCM_F32LE),
        (0x0050, _) => Some(codec_names::MP2),
        (0x0055, _) => Some(codec_names::MP3),
        (0x00FF, _) => Some(codec_names::AAC),
        (0x0161, _) => Some(codec_names::WMAV2),
        (0x2000, _) => Some(codec_names::AC3),
        (0x2001, _) => Some(codec_names::DTS),
        (0xF1AC, _) => Some(codec_names::FLAC),
        _ => None,
    };
    MatroskaCodec {
        codec,
        tag: CodecTag(tag),
        channels: Some(channels),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(codec_id: &str, private: &[u8], bit_depth: u64) -> MatroskaTrack {
        let mut track = MatroskaTrack::parse(&[]).expect("empty track");
        track.codec_id = Some(codec_id.to_owned());
        track.codec_private = private.to_vec();
        track.audio.bit_depth = bit_depth;
        track
    }

    #[test]
    fn prefixes_depths_and_compatibility_tracks() {
        assert_eq!(
            MatroskaCodec::of(&track("A_AAC/MPEG4/LC/SBR", &[], 0)).codec,
            Some(codec_names::AAC)
        );
        assert_eq!(
            MatroskaCodec::of(&track("S_TEXT/UTF8", &[], 0)).codec,
            Some(codec_names::SUBRIP)
        );
        assert_eq!(
            MatroskaCodec::of(&track("A_PCM/INT/LIT", &[], 24)).codec,
            Some(codec_names::PCM_S24LE)
        );
        assert_eq!(MatroskaCodec::of(&track("V_UNKNOWN", &[], 0)).codec, None);
        let mut bitmap = vec![0_u8; 40];
        bitmap[16..20].copy_from_slice(b"XVID");
        let vfw = MatroskaCodec::of(&track("V_MS/VFW/FOURCC", &bitmap, 0));
        assert_eq!(vfw.codec, Some(codec_names::MPEG4));
        assert_eq!(vfw.tag.text(), "XVID");
        let mut wave = vec![0_u8; 18];
        wave[0] = 0x55;
        wave[2] = 2;
        let acm = MatroskaCodec::of(&track("A_MS/ACM", &wave, 0));
        assert_eq!(
            (acm.codec, acm.tag.hex(), acm.channels),
            (Some(codec_names::MP3), "0x0055".to_owned(), Some(2))
        );
    }
}
