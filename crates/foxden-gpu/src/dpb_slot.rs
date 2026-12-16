//! `DpbSlot`: where a decoded picture lives in the Vulkan decoded picture
//! buffer (H.264 and HEVC alike).

/// A slot of the Vulkan decoded picture buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DpbSlot(pub u8);
