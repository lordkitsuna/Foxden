//! What the AV1 stream state hands to the Vulkan decoder: one frame to
//! decode with the reference frames it uses, or one decoded frame to
//! output.

use std::rc::Rc;

use cros_codecs::codec::av1::parser::FrameHeaderObu;
use cros_codecs::codec::av1::parser::FrameType;
use cros_codecs::codec::av1::parser::NUM_REF_FRAMES;
use cros_codecs::codec::av1::parser::REFS_PER_FRAME;
use cros_codecs::codec::av1::parser::SequenceHeaderObu;

use crate::dpb_slot::DpbSlot;
use crate::film_grain::FilmGrain;
use crate::hdr_metadata::HdrMetadata;
use crate::picture_id::PictureId;

/// A decoded frame as a reference: what Vulkan's
/// `StdVideoDecodeAV1ReferenceInfo` keeps of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1Reference {
    /// Where its decoded frame is.
    pub slot: DpbSlot,
    /// Its `frame_type`.
    pub frame_type: FrameType,
    /// Its `OrderHint`.
    pub order_hint: u32,
    /// Its `OrderHints`, by reference frame name (`INTRA_FRAME` first).
    pub saved_order_hints: [u32; NUM_REF_FRAMES],
    /// Its `RefFrameSignBias`, bit `i` for reference frame name `i`.
    pub sign_bias: u8,
    /// Its header's `disable_frame_end_update_cdf`.
    pub disable_frame_end_update_cdf: bool,
    /// Its header's `segmentation_enabled`.
    pub segmentation_enabled: bool,
}

impl Av1Reference {
    /// `header`'s frame decoded into `slot`.
    pub(crate) fn new(slot: DpbSlot, header: &FrameHeaderObu) -> Self {
        // cros-codecs keeps `RefFrameSignBias` from `LAST_FRAME` (1) on,
        // at index 0.
        let mut sign_bias = 0;
        for (index, biased) in header
            .ref_frame_sign_bias
            .iter()
            .take(REFS_PER_FRAME)
            .enumerate()
        {
            if *biased {
                sign_bias |= 1 << (index + 1);
            }
        }
        Self {
            slot,
            frame_type: header.frame_type,
            order_hint: header.order_hint,
            saved_order_hints: header.order_hints,
            sign_bias,
            disable_frame_end_update_cdf: header.disable_frame_end_update_cdf,
            segmentation_enabled: header.segmentation_params.segmentation_enabled,
        }
    }
}

/// Where one tile's data is in a frame's bitstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1Tile {
    /// Where its data starts, past its `tile_size_minus_1`.
    pub offset: u32,
    /// Its data's length in bytes.
    pub size: u32,
}

/// One frame, complete with all its tiles, ready to decode.
#[derive(Debug, Clone)]
pub struct Av1Picture {
    /// Its place in decode order.
    pub id: PictureId,
    /// The timestamp passed with the data that held it.
    pub timestamp: u64,
    /// The slot the decoded frame is written to.
    pub slot: DpbSlot,
    /// The decoded frames it predicts from, each once.
    pub references: Vec<Av1Reference>,
    /// The slot of each reference frame name from `LAST_FRAME` to
    /// `ALTREF_FRAME` (`ref_frame_idx`); none for intra frames.
    pub reference_slots: [Option<DpbSlot>; REFS_PER_FRAME],
    /// The frame header OBU (or frame OBU) and the tile group OBUs, each
    /// with its size field.
    pub bitstream: Vec<u8>,
    /// Where the frame header OBU (or frame OBU) starts in `bitstream`.
    pub frame_header_offset: u32,
    /// Every tile, in tile order.
    pub tiles: Vec<Av1Tile>,
    /// The HDR metadata the stream's metadata OBUs last gave.
    pub hdr: HdrMetadata,
    pub(crate) header: Box<FrameHeaderObu>,
    pub(crate) sequence: Rc<SequenceHeaderObu>,
}

impl Av1Picture {
    /// The sequence header the frame was coded with.
    pub fn sequence(&self) -> &SequenceHeaderObu {
        &self.sequence
    }

    /// The frame's header.
    pub fn header(&self) -> &FrameHeaderObu {
        &self.header
    }

    /// The frame as a reference for later ones.
    pub fn as_reference(&self) -> Av1Reference {
        Av1Reference::new(self.slot, &self.header)
    }

    /// Whether it is output as soon as it is decoded (`show_frame`); a
    /// hidden frame may be output later by `show_existing_frame`.
    pub fn is_shown(&self) -> bool {
        self.header.show_frame
    }
}

/// What the stream state asks of its decoder, in order.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Decode this frame into its slot.
    Decode(Box<Av1Picture>),
    /// The frame in `slot` is next in output order. Its slot stays
    /// untouched until the next `Decode`.
    Output {
        /// The frame, as its `Decode` named it.
        picture: PictureId,
        /// The slot it was decoded into.
        slot: DpbSlot,
        /// The timestamp of the temporal unit that shows it.
        timestamp: u64,
        /// The film grain to add as it is shown (the decoded frame has
        /// none).
        film_grain: Option<Box<FilmGrain>>,
    },
}
