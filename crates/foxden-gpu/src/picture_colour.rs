//! `PictureColour`: a decoded picture's colours as the stage reads them.

use crate::hdr_metadata::HdrMetadata;
use crate::video_colour::VideoColour;

/// A picture's colour description and, for HDR pictures, the metadata
/// tone mapping uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureColour {
    /// Primaries, transfer, matrix and range.
    pub description: VideoColour,
    /// The HDR10 metadata; empty for SDR pictures and silent streams.
    pub hdr: HdrMetadata,
}

impl PictureColour {
    /// A picture without HDR metadata.
    #[must_use]
    pub fn without_hdr(description: VideoColour) -> Self {
        Self {
            description,
            hdr: HdrMetadata::default(),
        }
    }
}

impl From<VideoColour> for PictureColour {
    /// A picture without HDR metadata.
    fn from(description: VideoColour) -> Self {
        Self::without_hdr(description)
    }
}
