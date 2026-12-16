//! Codec names as ffprobe prints them (`codec_name`, `codec_long_name`).

/// A codec's ffmpeg name and long name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecName {
    pub name: &'static str,
    pub long_name: &'static str,
}

const fn codec(name: &'static str, long_name: &'static str) -> CodecName {
    CodecName { name, long_name }
}

pub const H264: CodecName = codec("h264", "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10");
pub const HEVC: CodecName = codec("hevc", "H.265 / HEVC (High Efficiency Video Coding)");
pub const AV1: CodecName = codec("av1", "Alliance for Open Media AV1");
pub const VP9: CodecName = codec("vp9", "Google VP9");
pub const VP8: CodecName = codec("vp8", "On2 VP8");
pub const MPEG4: CodecName = codec("mpeg4", "MPEG-4 part 2");
pub const MPEG2VIDEO: CodecName = codec("mpeg2video", "MPEG-2 video");
pub const MPEG1VIDEO: CodecName = codec("mpeg1video", "MPEG-1 video");
pub const MJPEG: CodecName = codec("mjpeg", "Motion JPEG");
pub const PNG: CodecName = codec("png", "PNG (Portable Network Graphics) image");
pub const PRORES: CodecName = codec("prores", "Apple ProRes (iCodec Pro)");
pub const VC1: CodecName = codec("vc1", "SMPTE VC-1");
pub const AAC: CodecName = codec("aac", "AAC (Advanced Audio Coding)");
pub const MP3: CodecName = codec("mp3", "MP3 (MPEG audio layer 3)");
pub const AC3: CodecName = codec("ac3", "ATSC A/52A (AC-3)");
pub const EAC3: CodecName = codec("eac3", "ATSC A/52B (AC-3, E-AC-3)");
pub const DTS: CodecName = codec("dts", "DCA (DTS Coherent Acoustics)");
pub const TRUEHD: CodecName = codec("truehd", "TrueHD");
pub const OPUS: CodecName = codec("opus", "Opus (Opus Interactive Audio Codec)");
pub const VORBIS: CodecName = codec("vorbis", "Vorbis");
pub const FLAC: CodecName = codec("flac", "FLAC (Free Lossless Audio Codec)");
pub const ALAC: CodecName = codec("alac", "ALAC (Apple Lossless Audio Codec)");
pub const PCM_S16LE: CodecName = codec("pcm_s16le", "PCM signed 16-bit little-endian");
pub const PCM_S16BE: CodecName = codec("pcm_s16be", "PCM signed 16-bit big-endian");
pub const PCM_S24BE: CodecName = codec("pcm_s24be", "PCM signed 24-bit big-endian");
pub const MOV_TEXT: CodecName = codec("mov_text", "MOV text");
pub const WEBVTT: CodecName = codec("webvtt", "WebVTT subtitle");
pub const TTML: CodecName = codec("ttml", "Timed Text Markup Language");
pub const EIA_608: CodecName = codec("eia_608", "EIA-608 closed captions");
pub const DVD_SUBTITLE: CodecName = codec("dvd_subtitle", "DVD subtitles");
pub const BIN_DATA: CodecName = codec("bin_data", "binary data");
pub const MP1: CodecName = codec("mp1", "MP1 (MPEG audio layer 1)");
pub const MP2: CodecName = codec("mp2", "MP2 (MPEG audio layer 2)");
pub const PCM_F32LE: CodecName = codec("pcm_f32le", "PCM 32-bit floating point little-endian");
pub const PCM_F64LE: CodecName = codec("pcm_f64le", "PCM 64-bit floating point little-endian");
pub const PCM_S24LE: CodecName = codec("pcm_s24le", "PCM signed 24-bit little-endian");
pub const PCM_S32LE: CodecName = codec("pcm_s32le", "PCM signed 32-bit little-endian");
pub const PCM_S32BE: CodecName = codec("pcm_s32be", "PCM signed 32-bit big-endian");
pub const PCM_S64LE: CodecName = codec("pcm_s64le", "PCM signed 64-bit little-endian");
pub const PCM_F16LE: CodecName = codec("pcm_f16le", "PCM 16.8 floating point little-endian");
pub const PCM_F24LE: CodecName = codec("pcm_f24le", "PCM 24.0 floating point little-endian");
pub const PCM_ALAW: CodecName = codec("pcm_alaw", "PCM A-law / G.711 A-law");
pub const PCM_MULAW: CodecName = codec("pcm_mulaw", "PCM mu-law / G.711 mu-law");
pub const BMP: CodecName = codec("bmp", "BMP (Windows and OS/2 bitmap)");
pub const PCM_U8: CodecName = codec("pcm_u8", "PCM unsigned 8-bit");
pub const MLP: CodecName = codec("mlp", "MLP (Meridian Lossless Packing)");
pub const TTA: CodecName = codec("tta", "TTA (True Audio)");
pub const WAVPACK: CodecName = codec("wavpack", "WavPack");
pub const QDMC: CodecName = codec("qdmc", "QDesign Music");
pub const QDM2: CodecName = codec("qdm2", "QDesign Music Codec 2");
pub const RA_144: CodecName = codec("ra_144", "RealAudio 1.0 (14.4K)");
pub const RA_288: CodecName = codec("ra_288", "RealAudio 2.0 (28.8K)");
pub const COOK: CodecName = codec("cook", "Cook / Cooker / Gecko (RealAudio G2)");
pub const ATRAC3: CodecName = codec("atrac3", "ATRAC3 (Adaptive TRansform Acoustic Coding 3)");
pub const SIPR: CodecName = codec("sipr", "RealAudio SIPR / ACELP.NET");
pub const WMAV2: CodecName = codec("wmav2", "Windows Media Audio 2");
pub const SUBRIP: CodecName = codec("subrip", "SubRip subtitle");
pub const TEXT: CodecName = codec("text", "raw UTF-8 text");
pub const ASS: CodecName = codec("ass", "ASS (Advanced SSA) subtitle");
pub const DVB_SUBTITLE: CodecName = codec("dvb_subtitle", "DVB subtitles");
pub const HDMV_PGS_SUBTITLE: CodecName = codec(
    "hdmv_pgs_subtitle",
    "HDMV Presentation Graphic Stream subtitles",
);
pub const HDMV_TEXT_SUBTITLE: CodecName = codec("hdmv_text_subtitle", "HDMV Text subtitle");
pub const ARIB_CAPTION: CodecName = codec("arib_caption", "ARIB STD-B24 caption");
pub const AVS2: CodecName = codec("avs2", "AVS2-P2/IEEE1857.4");
pub const AVS3: CodecName = codec("avs3", "AVS3-P2/IEEE1857.10");
pub const DIRAC: CodecName = codec("dirac", "Dirac");
pub const FFV1: CodecName = codec("ffv1", "FFmpeg video codec #1");
pub const MSMPEG4V3: CodecName = codec("msmpeg4v3", "MPEG-4 part 2 Microsoft variant version 3");
pub const RV10: CodecName = codec("rv10", "RealVideo 1.0");
pub const RV20: CodecName = codec("rv20", "RealVideo 2.0");
pub const RV30: CodecName = codec("rv30", "RealVideo 3.0");
pub const RV40: CodecName = codec("rv40", "RealVideo 4.0");
pub const SNOW: CodecName = codec("snow", "Snow");
pub const THEORA: CodecName = codec("theora", "Theora");
pub const RAWVIDEO: CodecName = codec("rawvideo", "raw video");
pub const WMV3: CodecName = codec("wmv3", "Windows Media Video 9");
pub const GIF: CodecName = codec("gif", "CompuServe GIF (Graphics Interchange Format)");
pub const TIFF: CodecName = codec("tiff", "TIFF image");
pub const TTF: CodecName = codec("ttf", "TrueType font");
pub const OTF: CodecName = codec("otf", "OpenType font");

/// The codec of an MP4 sample entry type, if the type alone decides it
/// (`mp4a`/`mp4v` need the ES descriptor: [`mp4_object_type`]).
#[must_use]
pub fn mp4_sample_entry(fourcc: [u8; 4]) -> Option<CodecName> {
    Some(match &fourcc {
        b"avc1" | b"avc2" | b"avc3" | b"avc4" => H264,
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => HEVC,
        b"av01" => AV1,
        b"vp09" => VP9,
        b"vp08" => VP8,
        b"mjpa" | b"mjpb" | b"jpeg" => MJPEG,
        b"png " => PNG,
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => PRORES,
        b"vc-1" => VC1,
        b"ac-3" => AC3,
        b"ec-3" => EAC3,
        b"dtsc" | b"dtsh" | b"dtsl" | b"dtse" | b"dtsx" => DTS,
        b"mlpa" => TRUEHD,
        b"Opus" => OPUS,
        b"fLaC" => FLAC,
        b"alac" => ALAC,
        b".mp3" => MP3,
        b"sowt" => PCM_S16LE,
        b"twos" => PCM_S16BE,
        b"in24" => PCM_S24BE,
        b"tx3g" | b"text" => MOV_TEXT,
        b"wvtt" => WEBVTT,
        b"stpp" => TTML,
        b"c608" => EIA_608,
        b"mp4s" => DVD_SUBTITLE,
        _ => return None,
    })
}

/// The codec of an MPEG-4 `objectTypeIndication` (`ff_mp4_obj_type`).
#[must_use]
pub fn mp4_object_type(object_type: u8) -> Option<CodecName> {
    Some(match object_type {
        0x20 => MPEG4,
        0x21 => H264,
        0x23 => HEVC,
        0x40 | 0x66..=0x68 => AAC,
        0x60..=0x65 => MPEG2VIDEO,
        0x69 | 0x6B => MP3,
        0x6A => MPEG1VIDEO,
        0x6C => MJPEG,
        0x6D => PNG,
        0xA3 => VC1,
        0xA5 => AC3,
        0xA6 => EAC3,
        0xA9..=0xAC => DTS,
        0xAD => OPUS,
        0xDD => VORBIS,
        0xE0 => DVD_SUBTITLE,
        _ => return None,
    })
}
