//! What the HEVC stream state hands to the Vulkan decoder: one picture to
//! decode with its reference picture set, or one decoded picture to
//! output.

use std::rc::Rc;

use cros_codecs::codec::h265::parser::Pps;
use cros_codecs::codec::h265::parser::SliceHeader;
use cros_codecs::codec::h265::parser::Sps;

use crate::dpb_slot::DpbSlot;
use crate::hdr_metadata::HdrMetadata;
use crate::picture_id::PictureId;

/// A reference picture the current one may use, or keeps for later ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HevcReference {
    /// Where its decoded picture is.
    pub slot: DpbSlot,
    /// Its `PicOrderCntVal`.
    pub order: i32,
    /// Marked "used for long-term reference".
    pub long_term: bool,
}

/// One picture, complete with all its slice segments, ready to decode.
#[derive(Debug, Clone)]
pub struct HevcPicture {
    /// Its place in decode order.
    pub id: PictureId,
    /// The timestamp passed with the data that started the picture.
    pub timestamp: u64,
    /// The slot the decoded picture is written to.
    pub slot: DpbSlot,
    /// The DPB slots its sequence needs (`HevcStream::slot_count` when
    /// it began): a stream that changes sequence changes this, so a
    /// decoder is sized by the picture, not by the stream's last value.
    pub slot_count: usize,
    /// `PicOrderCntVal`.
    pub order: i32,
    /// An IRAP picture (IDR, CRA or BLA).
    pub is_irap: bool,
    /// An IDR picture.
    pub is_idr: bool,
    /// Every reference picture of the reference picture set (8.3.2): the
    /// DPB's pictures still marked as references, with this picture's
    /// lists below naming those it predicts from.
    pub references: Vec<HevcReference>,
    /// `RefPicSetStCurrBefore`: short-term references before it in
    /// output order that it uses.
    pub st_curr_before: Vec<DpbSlot>,
    /// `RefPicSetStCurrAfter`: short-term references after it in output
    /// order that it uses.
    pub st_curr_after: Vec<DpbSlot>,
    /// `RefPicSetLtCurr`: long-term references it uses.
    pub lt_curr: Vec<DpbSlot>,
    /// The slice segment NAL units, each with its start code.
    pub bitstream: Vec<u8>,
    /// Where each slice segment starts in `bitstream`.
    pub slice_offsets: Vec<u32>,
    /// The HDR10 metadata the stream's SEI messages last gave.
    pub hdr: HdrMetadata,
    /// The first slice segment's header.
    pub(crate) header: Box<SliceHeader>,
    pub(crate) sps: Rc<Sps>,
    pub(crate) pps: Rc<Pps>,
}

impl HevcPicture {
    /// The sequence parameter set the picture was coded with.
    pub fn sps(&self) -> &Sps {
        &self.sps
    }

    /// The picture parameter set the picture was coded with.
    pub fn pps(&self) -> &Pps {
        &self.pps
    }

    /// The header of the picture's first slice segment.
    pub fn header(&self) -> &SliceHeader {
        &self.header
    }
}

/// What the stream state asks of its decoder, in order.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Decode this picture into its slot.
    Decode(Box<HevcPicture>),
    /// The picture in `slot` is next in output order. Its slot stays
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
