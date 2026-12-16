//! `CodecCapability`: what a device can do with one profile in one
//! direction (`vkGetPhysicalDeviceVideoCapabilitiesKHR`).

use std::fmt;

use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;

/// A picture size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Extent {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
}

impl Extent {
    /// A `width` by `height` picture.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Whether `self` fits between `min` and `max` in both directions.
    #[must_use]
    pub fn is_within(self, min: Self, max: Self) -> bool {
        (min.width..=max.width).contains(&self.width)
            && (min.height..=max.height).contains(&self.height)
    }
}

impl fmt::Display for Extent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}x{}", self.width, self.height)
    }
}

/// A codec level as its specification writes it (`5.1` is major 5,
/// minor 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CodecLevel {
    /// The part before the dot.
    pub major: u8,
    /// The part after the dot.
    pub minor: u8,
}

impl CodecLevel {
    /// Level `major.minor`.
    #[must_use]
    pub fn new(major: u8, minor: u8) -> Self {
        Self { major, minor }
    }
}

impl fmt::Display for CodecLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.major, self.minor)
    }
}

/// The limits of one supported profile in one direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecCapability {
    /// Decoding or encoding.
    pub direction: CodecDirection,
    /// The profile and bit depth.
    pub profile: CodecProfile,
    /// The smallest coded picture.
    pub min_extent: Extent,
    /// The largest coded picture.
    pub max_extent: Extent,
    /// Reference picture slots a session may hold (the decoded picture
    /// buffer).
    pub max_reference_slots: u32,
    /// References one picture may use.
    pub max_active_references: u32,
    /// The highest level, when the driver reports a known one.
    pub max_level: Option<CodecLevel>,
    /// Pictures are coded at their own size only when it is whole steps
    /// of this (AV1 encode, which codes whole blocks and cannot crop the
    /// rest); `None` when any size is (the codec crops).
    pub frame_alignment: Option<Extent>,
}

impl CodecCapability {
    /// Whether a picture of `extent` fits this capability.
    #[must_use]
    pub fn fits(&self, extent: Extent) -> bool {
        extent.is_within(self.min_extent, self.max_extent)
    }

    /// Whether a picture of `extent` is coded at its own size (whole
    /// steps of `frame_alignment`); its limits are `fits`'.
    #[must_use]
    pub fn is_aligned(&self, extent: Extent) -> bool {
        self.frame_alignment.is_none_or(|step| {
            extent.width.is_multiple_of(step.width.max(1))
                && extent.height.is_multiple_of(step.height.max(1))
        })
    }
}

impl fmt::Display for CodecCapability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} up to {}",
            self.profile, self.direction, self.max_extent
        )?;
        if let Some(level) = self.max_level {
            write!(formatter, " level {level}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_encoders_take_only_whole_blocks() {
        let mut codec = CodecCapability {
            direction: CodecDirection::Encode,
            profile: CodecProfile::Av1Main,
            min_extent: Extent::new(128, 128),
            max_extent: Extent::new(8192, 4352),
            max_reference_slots: 9,
            max_active_references: 1,
            max_level: None,
            frame_alignment: Some(Extent::new(64, 16)),
        };
        assert!(codec.is_aligned(Extent::new(1280, 720)));
        assert!(codec.is_aligned(Extent::new(3840, 2160)));
        assert!(!codec.is_aligned(Extent::new(1920, 1080)), "1080 rows");
        assert!(!codec.is_aligned(Extent::new(1000, 720)), "1000 columns");
        codec.frame_alignment = None;
        assert!(codec.is_aligned(Extent::new(1920, 1080)), "cropping codecs");
    }
}
