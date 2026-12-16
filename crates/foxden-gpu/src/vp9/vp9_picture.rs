//! What the VP9 stream state hands to the Vulkan decoder: one frame to
//! decode with the reference frames it uses, or one decoded frame to
//! output.

use crate::dpb_slot::DpbSlot;
use crate::picture_id::PictureId;
use crate::vp9::frame_header::FrameHeader;

/// One frame, ready to decode.
#[derive(Debug, Clone)]
pub struct Vp9Picture {
    /// Its place in decode order.
    pub id: PictureId,
    /// The timestamp passed with the packet that held it.
    pub timestamp: u64,
    /// The slot the decoded frame is written to.
    pub slot: DpbSlot,
    /// The slots of the decoded frames it predicts from, each once.
    pub references: Vec<DpbSlot>,
    /// The slot of `LAST_FRAME`, `GOLDEN_FRAME` and `ALTREF_FRAME`; none
    /// for intra frames.
    pub reference_slots: [Option<DpbSlot>; 3],
    /// The frame's bytes (one frame of a superframe, without the index).
    pub bitstream: Vec<u8>,
    /// `UsePrevFrameMvs`: whether the previous decoded frame's motion
    /// vectors may be used (the same size, shown, not intra-only, and
    /// this frame not error resilient).
    pub use_previous_motion_vectors: bool,
    pub header: FrameHeader,
}

/// What the stream state asks of its decoder, in order.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Decode this frame into its slot.
    Decode(Box<Vp9Picture>),
    /// The frame in `slot` is next in output order. Its slot stays
    /// untouched until the next `Decode`.
    Output {
        /// The frame, as its `Decode` named it.
        picture: PictureId,
        /// The slot it was decoded into.
        slot: DpbSlot,
        /// The timestamp of the packet that shows it.
        timestamp: u64,
    },
}
