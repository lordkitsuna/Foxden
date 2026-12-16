//! The VP9 stream state: packets in, frames to decode and frames to
//! output out, with the eight reference slots mapped to DPB slots.

use std::collections::VecDeque;

use crate::decode_error::DecodeError;
use crate::dpb_slot::DpbSlot;
use crate::picture_id::PictureId;
use crate::vp9::frame_header::FrameHeader;
use crate::vp9::frame_header::FrameKind;
use crate::vp9::header_parser::HeaderParser;
use crate::vp9::superframe::Superframe;
use crate::vp9::vp9_picture::StreamEvent;
use crate::vp9::vp9_picture::Vp9Picture;

/// DPB slots: the eight reference slots and the frame being decoded.
const SLOT_COUNT: u8 = 9;

/// The VP9 stream state of one decode job: profiles 0 and 2 (4:2:0 at 8
/// or 10 bits), packets as WebM, MP4 and IVF carry them.
#[derive(Default)]
pub struct Vp9Stream {
    parser: HeaderParser,
    /// The decoded frame each reference slot holds.
    reference_frames: [Option<StoredFrame>; 8],
    /// The last frame decoded (not one shown again).
    previous: Option<PreviousFrame>,
    /// Whether a key frame came: frames before the first are dropped.
    started: bool,
    next_id: u64,
    events: VecDeque<StreamEvent>,
}

/// A decoded frame in a reference slot.
#[derive(Debug, Clone, Copy)]
struct StoredFrame {
    id: PictureId,
    slot: DpbSlot,
}

/// What `UsePrevFrameMvs` looks at in the last decoded frame.
#[derive(Debug, Clone, Copy)]
struct PreviousFrame {
    slot: DpbSlot,
    width: u32,
    height: u32,
    intra_only: bool,
    shown: bool,
}

impl Vp9Stream {
    /// An empty stream state, waiting for the first key frame.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one packet (a frame, or a superframe of several).
    /// `timestamp` goes with the frames it holds and shows.
    pub fn push(&mut self, timestamp: u64, packet: &[u8]) -> Result<(), DecodeError> {
        for frame in Superframe::try_new(packet)?.frames {
            let header = self.parser.parse(frame)?;
            if header.show_existing_frame {
                self.show_existing_frame(timestamp, &header)?;
            } else {
                self.frame(timestamp, header, frame)?;
            }
        }
        Ok(())
    }

    /// Ends the stream (every frame is handed on as it comes).
    pub fn finish(&mut self) -> Result<(), DecodeError> {
        Ok(())
    }

    /// The next thing to do, in order.
    pub fn next_event(&mut self) -> Option<StreamEvent> {
        self.events.pop_front()
    }

    /// How many DPB slots the decoder needs, once decoding started.
    pub fn slot_count(&self) -> Option<usize> {
        self.started.then_some(usize::from(SLOT_COUNT))
    }

    fn frame(
        &mut self,
        timestamp: u64,
        header: FrameHeader,
        data: &[u8],
    ) -> Result<(), DecodeError> {
        if header.profile == 1 || header.profile == 3 {
            return Err(DecodeError::Unsupported("VP9 profiles 1 and 3"));
        }
        if header.colour.bit_depth == 12 {
            return Err(DecodeError::Unsupported("12 bit VP9"));
        }
        if !self.started && header.kind != FrameKind::Key {
            // Decoding starts at a key frame.
            return Ok(());
        }
        if header.width == 0 {
            return Err(DecodeError::InvalidStream(
                "a VP9 frame sized after an empty slot".to_owned(),
            ));
        }
        self.started = true;
        let reference_slots = self.reference_slots(&header)?;
        let mut references = Vec::with_capacity(3);
        for slot in reference_slots.iter().flatten() {
            if !references.contains(slot) {
                references.push(*slot);
            }
        }
        let use_previous_motion_vectors = self.use_previous_motion_vectors(&header);
        let id = PictureId(self.next_id);
        self.next_id += 1;
        let slot = self.free_slot();
        self.previous = Some(PreviousFrame {
            slot,
            width: header.width,
            height: header.height,
            intra_only: header.kind == FrameKind::IntraOnly,
            shown: header.show_frame,
        });
        for (index, stored) in self.reference_frames.iter_mut().enumerate() {
            if header.refresh_frame_flags & (1 << index) != 0 {
                *stored = Some(StoredFrame { id, slot });
            }
        }
        let output = header.show_frame.then_some(StreamEvent::Output {
            picture: id,
            slot,
            timestamp,
        });
        self.events
            .push_back(StreamEvent::Decode(Box::new(Vp9Picture {
                id,
                timestamp,
                slot,
                references,
                reference_slots,
                bitstream: data.to_vec(),
                use_previous_motion_vectors,
                header,
            })));
        self.events.extend(output);
        Ok(())
    }

    /// The DPB slots of an inter frame's `LAST_FRAME`, `GOLDEN_FRAME` and
    /// `ALTREF_FRAME`.
    fn reference_slots(&self, header: &FrameHeader) -> Result<[Option<DpbSlot>; 3], DecodeError> {
        let mut slots = [None; 3];
        if header.kind == FrameKind::Inter {
            for (slot, index) in slots.iter_mut().zip(header.ref_frame_idx) {
                let stored = self.reference_frames[usize::from(index)].ok_or_else(|| {
                    DecodeError::InvalidStream(format!("a VP9 frame refers to empty slot {index}"))
                })?;
                *slot = Some(stored.slot);
            }
        }
        Ok(slots)
    }

    /// `UsePrevFrameMvs`: the last decoded frame has this frame's size,
    /// was shown and was not intra-only, and this frame is an inter frame
    /// and not error resilient.
    fn use_previous_motion_vectors(&self, header: &FrameHeader) -> bool {
        !header.is_intra()
            && !header.error_resilient_mode
            && self.previous.is_some_and(|previous| {
                previous.width == header.width
                    && previous.height == header.height
                    && !previous.intra_only
                    && previous.shown
            })
    }

    /// Outputs the frame in slot `frame_to_show_map_idx` again.
    fn show_existing_frame(
        &mut self,
        timestamp: u64,
        header: &FrameHeader,
    ) -> Result<(), DecodeError> {
        let index = usize::from(header.frame_to_show_map_idx);
        let Some(stored) = self.reference_frames[index] else {
            if self.started {
                return Err(DecodeError::InvalidStream(format!(
                    "show_existing_frame of empty slot {index}"
                )));
            }
            return Ok(());
        };
        self.events.push_back(StreamEvent::Output {
            picture: stored.id,
            slot: stored.slot,
            timestamp,
        });
        Ok(())
    }

    /// A DPB slot no reference slot holds, other than the last decoded
    /// frame's when another is free (the decoder may read that frame's
    /// motion vectors).
    fn free_slot(&self) -> DpbSlot {
        let held = |slot: DpbSlot| {
            self.reference_frames
                .iter()
                .flatten()
                .any(|stored| stored.slot == slot)
        };
        let previous = self.previous.map(|previous| previous.slot);
        let mut free = (0..SLOT_COUNT).map(DpbSlot).filter(|slot| !held(*slot));
        let first = free
            .next()
            .expect("eight reference frames leave one of nine slots free");
        if Some(first) != previous {
            return first;
        }
        free.next().unwrap_or(first)
    }
}
