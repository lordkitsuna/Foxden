//! `PictureId`: a picture's place in decode order (H.264 and HEVC alike).

/// A picture's place in decode order (0 for the first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureId(pub u64);
