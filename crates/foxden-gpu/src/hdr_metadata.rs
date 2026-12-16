//! `HdrMetadata`: HDR10 static metadata, as HEVC's SEI messages carry it.

/// A CIE 1931 chromaticity in the SEI message's 0.00002 steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chromaticity {
    pub x: u16,
    pub y: u16,
}

/// The mastering display (`mastering_display_colour_volume`, H.265
/// D.3.28) in the SEI message's units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// The red primary.
    pub red: Chromaticity,
    /// The green primary.
    pub green: Chromaticity,
    /// The blue primary.
    pub blue: Chromaticity,
    /// The white point.
    pub white: Chromaticity,
    /// The peak luminance, in 0.0001 cd/m² steps.
    pub max_luminance: u32,
    /// The black level, in 0.0001 cd/m² steps.
    pub min_luminance: u32,
}

/// Content light levels (`content_light_level_info`, D.3.35).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentLight {
    /// MaxCLL: the brightest pixel, in cd/m².
    pub max_content: u16,
    /// MaxFALL: the brightest frame's average, in cd/m².
    pub max_frame_average: u16,
}

/// What a stream says about its HDR content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HdrMetadata {
    /// `None` when the stream sent no mastering display message.
    pub mastering_display: Option<MasteringDisplay>,
    /// `None` when the stream sent no content light message.
    pub content_light: Option<ContentLight>,
}
