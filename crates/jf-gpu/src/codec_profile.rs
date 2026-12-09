//! `VideoCodec` and `CodecProfile`: the codecs and profiles the GPU
//! pipeline asks a device about.

use std::fmt;

/// A video codec Vulkan Video covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    /// H.264 (AVC).
    H264,
    /// H.265 (HEVC).
    Hevc,
    Av1,
    Vp9,
}

impl VideoCodec {
    /// The codec name as Jellyfin writes it (`h264`, `hevc`, `av1`, `vp9`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
            Self::Vp9 => "vp9",
        }
    }
}

impl fmt::Display for VideoCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Decoding or encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodecDirection {
    /// Compressed pictures in, raw pictures out.
    Decode,
    /// Raw pictures in, compressed pictures out.
    Encode,
}

impl fmt::Display for CodecDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Decode => "decode",
            Self::Encode => "encode",
        })
    }
}

/// A codec profile with its bit depth (4:2:0 chroma throughout; the
/// pipeline handles nothing else).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodecProfile {
    H264Baseline,
    H264Main,
    H264High,
    HevcMain,
    HevcMain10,
    /// AV1 Main profile, 8 bits.
    Av1Main,
    /// AV1 Main profile, 10 bits.
    Av1Main10,
    /// VP9 profile 0 (8 bits).
    Vp9Profile0,
    /// VP9 profile 2 (10 bits).
    Vp9Profile2,
}

impl CodecProfile {
    /// Every profile, in the order capabilities are listed.
    pub const ALL: [Self; 9] = [
        Self::H264Baseline,
        Self::H264Main,
        Self::H264High,
        Self::HevcMain,
        Self::HevcMain10,
        Self::Av1Main,
        Self::Av1Main10,
        Self::Vp9Profile0,
        Self::Vp9Profile2,
    ];

    /// The codec the profile belongs to.
    #[must_use]
    pub fn codec(self) -> VideoCodec {
        match self {
            Self::H264Baseline | Self::H264Main | Self::H264High => VideoCodec::H264,
            Self::HevcMain | Self::HevcMain10 => VideoCodec::Hevc,
            Self::Av1Main | Self::Av1Main10 => VideoCodec::Av1,
            Self::Vp9Profile0 | Self::Vp9Profile2 => VideoCodec::Vp9,
        }
    }

    /// Bits per luma and chroma sample.
    #[must_use]
    pub fn bit_depth(self) -> u8 {
        match self {
            Self::HevcMain10 | Self::Av1Main10 | Self::Vp9Profile2 => 10,
            _ => 8,
        }
    }

    /// The profile name as ffprobe reports it (Jellyfin's `Profile`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::H264Baseline => "Constrained Baseline",
            Self::H264Main => "Main",
            Self::H264High => "High",
            Self::HevcMain => "Main",
            Self::HevcMain10 => "Main 10",
            Self::Av1Main | Self::Av1Main10 => "Main",
            Self::Vp9Profile0 => "Profile 0",
            Self::Vp9Profile2 => "Profile 2",
        }
    }
}

impl fmt::Display for CodecProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} {}-bit",
            self.codec(),
            self.name(),
            self.bit_depth()
        )
    }
}
