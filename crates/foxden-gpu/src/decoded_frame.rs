//! `DecodedFrame`: a decoded picture read back to the host, 8 or 10 bits.

use crate::nv12_frame::Nv12Frame;
use crate::nv12_frame::VisibleRect;
use crate::p010_frame::P010Frame;

/// A decoded picture in the format its bit depth decodes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedFrame {
    /// An 8-bit picture.
    Nv12(Nv12Frame),
    /// A 10-bit picture.
    P010(P010Frame),
}

impl DecodedFrame {
    /// The visible part as planar 4:2:0, `yuv420p` or `yuv420p10le`.
    ///
    /// # Panics
    /// `visible` reaches outside the frame.
    #[must_use]
    pub fn to_planar(&self, visible: VisibleRect) -> Vec<u8> {
        match self {
            Self::Nv12(frame) => frame.to_planar(visible),
            Self::P010(frame) => frame.to_planar(visible),
        }
    }
}
