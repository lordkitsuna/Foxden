//! What the H.264 stream state hands to the Vulkan decoder: one picture
//! to decode with its references, or one decoded picture to output.

use std::rc::Rc;

use cros_codecs::codec::h264::parser::Pps;
use cros_codecs::codec::h264::parser::Sps;

use crate::dpb_slot::DpbSlot;
use crate::picture_id::PictureId;

/// A picture's picture order counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OrderCounts {
    /// `TopFieldOrderCnt`.
    pub top: i32,
    /// `BottomFieldOrderCnt`.
    pub bottom: i32,
}

/// How long a reference picture stays one, with the number that
/// identifies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    /// Removed by the sliding window or an MMCO.
    ShortTerm { frame_num: u32 },
    /// Kept until an MMCO or IDR picture removes it.
    LongTerm { long_term_frame_idx: u32 },
}

/// A reference picture the current one may predict from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferencePicture {
    /// Where its decoded picture is.
    pub slot: DpbSlot,
    pub kind: ReferenceKind,
    pub order: OrderCounts,
}

/// One picture, complete with all its slices, ready to decode.
#[derive(Debug, Clone)]
pub struct H264Picture {
    /// Its place in decode order.
    pub id: PictureId,
    /// The timestamp passed with the data that started the picture.
    pub timestamp: u64,
    /// The slot the decoded picture is written to.
    pub slot: DpbSlot,
    /// The DPB slots its sequence needs (`H264Stream::slot_count` when
    /// it began): a stream that changes sequence changes this, so a
    /// decoder is sized by the picture, not by the stream's last value.
    pub slot_count: usize,
    /// `frame_num` from the slice headers.
    pub frame_num: u32,
    /// `idr_pic_id` for an IDR picture.
    pub idr_pic_id: Option<u16>,
    /// Its picture order counts.
    pub order: OrderCounts,
    /// Later pictures may predict from this one.
    pub is_reference: bool,
    /// Every slice is an I (or SI) slice.
    pub is_intra: bool,
    /// The references available while decoding it.
    pub references: Vec<ReferencePicture>,
    /// The slice NAL units, each with its start code.
    pub bitstream: Vec<u8>,
    /// Where each slice starts in `bitstream`.
    pub slice_offsets: Vec<u32>,
    pub(crate) sps: Rc<Sps>,
    pub(crate) pps: Rc<Pps>,
}

impl H264Picture {
    /// The sequence parameter set the picture was coded with.
    pub fn sps(&self) -> &Sps {
        &self.sps
    }

    /// The picture parameter set the picture was coded with.
    pub fn pps(&self) -> &Pps {
        &self.pps
    }
}

/// What the stream state asks of its decoder, in order.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Decode this picture into its slot.
    Decode(H264Picture),
    /// The picture in `slot` is next in display order. Its slot stays
    /// untouched until the next `Decode`.
    Output {
        /// The picture, as its `Decode` named it.
        picture: PictureId,
        /// The slot it was decoded into.
        slot: DpbSlot,
        /// The timestamp that came with it.
        timestamp: u64,
    },
}
