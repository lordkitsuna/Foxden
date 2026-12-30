//! `H264Stream`: the H.264 decoding process apart from the pixels. It
//! parses the parameter sets and slice headers, gathers each picture's
//! slices, computes picture order counts, marks references, keeps the
//! decoded picture buffer and decides the output order (H.264 8.2 and
//! C.4). The Vulkan decoder only follows its events.

use std::collections::VecDeque;
use std::io::Cursor;
use std::rc::Rc;

use cros_codecs::codec::h264::dpb::Dpb;
use cros_codecs::codec::h264::parser::MaxLongTermFrameIdx;
use cros_codecs::codec::h264::parser::Nalu;
use cros_codecs::codec::h264::parser::NaluType;
use cros_codecs::codec::h264::parser::Parser;
use cros_codecs::codec::h264::parser::Slice;
use cros_codecs::codec::h264::parser::Sps;
use cros_codecs::codec::h264::picture::IsIdr;
use cros_codecs::codec::h264::picture::PictureData;
use cros_codecs::codec::h264::picture::Reference;

use crate::decode_error::DecodeError;
use crate::dpb_slot::DpbSlot;
use crate::h264::h264_picture::H264Picture;
use crate::h264::h264_picture::OrderCounts;
use crate::h264::h264_picture::ReferenceKind;
use crate::h264::h264_picture::ReferencePicture;
use crate::h264::h264_picture::StreamEvent;
use crate::h264::picture_order::PictureOrder;
use crate::h264::reference_marking;
use crate::picture_id::PictureId;

/// The three-byte Annex B start code each slice is copied with.
const START_CODE: [u8; 3] = [0, 0, 1];

/// Whether `nal_unit_type` is reserved (17, 18, 22, 23) or unspecified
/// (24..=31): the decoding process ignores those (7.4.1), and
/// cros-codecs' parser rejects them.
fn is_ignored_type(kind: u8) -> bool {
    matches!(kind, 17 | 18 | 22..=31)
}

/// The H.264 stream state of one decode job. Progressive streams only:
/// interlaced coding, data partitioning and frame_num gaps are declined.
#[derive(Default)]
pub struct H264Stream {
    parser: Parser,
    dpb: Dpb<DecodedPicture>,
    order: PictureOrder,
    max_long_term_frame_idx: MaxLongTermFrameIdx,
    /// What the decoded picture buffer is sized for.
    format: Option<SequenceFormat>,
    current: Option<CurrentPicture>,
    next_id: u64,
    events: VecDeque<StreamEvent>,
}

/// A decoded picture as the DPB holds it.
#[derive(Debug, Clone, Copy)]
struct DecodedPicture {
    id: PictureId,
    slot: DpbSlot,
    timestamp: u64,
}

/// The picture whose slices are being gathered.
struct CurrentPicture {
    data: PictureData,
    picture: H264Picture,
}

/// The SPS values a change of which starts a new sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SequenceFormat {
    width: u32,
    height: u32,
    max_dpb_frames: usize,
    max_reorder_frames: usize,
}

impl SequenceFormat {
    fn from_sps(sps: &Sps) -> Self {
        let max_dpb_frames = sps.max_dpb_frames();
        let max_order_frames = sps.max_num_order_frames() as usize;
        Self {
            width: sps.width(),
            height: sps.height(),
            max_dpb_frames,
            max_reorder_frames: if max_order_frames > max_dpb_frames {
                0
            } else {
                max_order_frames
            },
        }
    }
}

impl H264Stream {
    /// An empty stream state, waiting for the first parameter sets.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds Annex B data holding whole NAL units (a demuxed packet, or a
    /// whole stream). `timestamp` goes with the pictures it starts.
    pub fn push(&mut self, timestamp: u64, data: &[u8]) -> Result<(), DecodeError> {
        let mut cursor = Cursor::new(data);
        loop {
            let position = usize::try_from(cursor.position()).unwrap_or(usize::MAX);
            let rest = data.get(position..).unwrap_or_default();
            let Some(found) = rest
                .windows(START_CODE.len())
                .position(|window| window == START_CODE)
            else {
                return Ok(());
            };
            let header = position + found + START_CODE.len();
            let kind = data.get(header).map_or(0, |byte| byte & 0x1F);
            if is_ignored_type(kind) {
                // Skipped: the search goes on after its start code.
                cursor.set_position(u64::try_from(header).unwrap_or(u64::MAX));
                continue;
            }
            let nalu = Nalu::next(&mut cursor).map_err(DecodeError::InvalidStream)?;
            self.nal_unit(timestamp, nalu)?;
        }
    }

    /// Ends the stream: the last picture is decoded and every picture
    /// still waiting is output.
    pub fn finish(&mut self) -> Result<(), DecodeError> {
        self.finish_picture()?;
        self.drain();
        Ok(())
    }

    /// The next thing to do, in order.
    pub fn next_event(&mut self) -> Option<StreamEvent> {
        self.events.pop_front()
    }

    /// How many DPB slots the decoder needs for the current sequence: the
    /// DPB's pictures and the one being decoded. Each picture keeps its
    /// own sequence's count (`H264Picture::slot_count`).
    pub fn slot_count(&self) -> Option<usize> {
        self.format.map(|format| format.max_dpb_frames + 1)
    }

    fn nal_unit(&mut self, timestamp: u64, nalu: Nalu<'_>) -> Result<(), DecodeError> {
        match nalu.header.type_ {
            NaluType::Slice | NaluType::SliceIdr => {
                let slice = self
                    .parser
                    .parse_slice_header(nalu)
                    .map_err(DecodeError::InvalidStream)?;
                self.slice(timestamp, &slice)
            }
            NaluType::SliceDpa | NaluType::SliceDpb | NaluType::SliceDpc => {
                Err(DecodeError::Unsupported("data partitioning"))
            }
            // 7.4.1.2.3: these come before the first slice of an access
            // unit, so the current picture is complete.
            NaluType::Sps => {
                self.finish_picture()?;
                self.parser
                    .parse_sps(&nalu)
                    .map_err(DecodeError::InvalidStream)?;
                Ok(())
            }
            NaluType::Pps => {
                self.finish_picture()?;
                self.parser
                    .parse_pps(&nalu)
                    .map_err(DecodeError::InvalidStream)?;
                Ok(())
            }
            NaluType::AuDelimiter | NaluType::Sei | NaluType::SeqEnd | NaluType::StreamEnd => {
                self.finish_picture()
            }
            // Filler, extensions of other layers (SVC, MVC) and the rest:
            // the base layer decodes without them.
            _ => Ok(()),
        }
    }

    fn slice(&mut self, timestamp: u64, slice: &Slice<'_>) -> Result<(), DecodeError> {
        if slice.header.field_pic_flag {
            return Err(DecodeError::Unsupported("interlaced coding"));
        }
        if slice.header.redundant_pic_cnt > 0 {
            // A redundant coded picture's slice: the primary picture is
            // decoded instead (decoders may ignore them, as ffmpeg's
            // does); taken in, its first slice would start a second
            // picture of the same frame_num.
            return Ok(());
        }
        if slice.header.first_mb_in_slice == 0 {
            self.finish_picture()?;
        }
        if self.current.is_none() {
            self.begin_picture(timestamp, slice)?;
        }
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| DecodeError::InvalidStream("a picture without slices".to_owned()))?;
        let picture = &mut current.picture;
        let offset = u32::try_from(picture.bitstream.len())
            .map_err(|_| DecodeError::InvalidStream("a picture over 4 GiB".to_owned()))?;
        picture.slice_offsets.push(offset);
        picture.bitstream.extend_from_slice(&START_CODE);
        picture.bitstream.extend_from_slice(slice.nalu.as_ref());
        let slice_type = slice.header.slice_type;
        picture.is_intra &= slice_type.is_i() || slice_type.is_si();
        Ok(())
    }

    /// Starts the picture of `slice`: its order counts, the references it
    /// may use and the slot it is decoded into (8.2.1, 8.2.4.1).
    fn begin_picture(&mut self, timestamp: u64, slice: &Slice<'_>) -> Result<(), DecodeError> {
        let header = &slice.header;
        let pps = Rc::clone(
            self.parser
                .get_pps(header.pic_parameter_set_id)
                .ok_or_else(|| {
                    DecodeError::InvalidStream(format!(
                        "slice refers to missing PPS {}",
                        header.pic_parameter_set_id
                    ))
                })?,
        );
        if pps.num_slice_groups_minus1 > 0 {
            // Flexible macroblock ordering (Baseline); Vulkan Video has no
            // slice groups.
            return Err(DecodeError::Unsupported("slice groups"));
        }
        let sps = Rc::clone(&pps.sps);
        self.start_sequence(&sps)?;

        let is_idr = slice.nalu.header.idr_pic_flag;
        if is_idr {
            self.order.start_idr();
        }
        let frame_num = u32::from(header.frame_num);
        let previous = self.order.reference_frame_num();
        if frame_num != previous && frame_num != (previous + 1) % sps.max_frame_num() {
            return Err(DecodeError::Unsupported("frame_num gaps"));
        }

        let mut data = PictureData::new_from_slice(slice, &sps, timestamp, None);
        self.order.compute(&mut data, &sps)?;
        if is_idr {
            // C.4.4: prior pictures are output unless the IDR picture
            // says to drop them.
            if data.ref_pic_marking.no_output_of_prior_pics_flag {
                self.dpb.clear();
            } else {
                self.drain();
            }
        }
        self.dpb
            .update_pic_nums(frame_num, sps.max_frame_num(), &data);

        let picture = H264Picture {
            id: PictureId(self.next_id),
            timestamp,
            slot: self.free_slot()?,
            slot_count: self.slot_count().unwrap_or(1),
            frame_num,
            idr_pic_id: match data.is_idr {
                IsIdr::Yes { idr_pic_id } => Some(idr_pic_id),
                IsIdr::No => None,
            },
            order: OrderCounts {
                top: data.top_field_order_cnt,
                bottom: data.bottom_field_order_cnt,
            },
            is_reference: data.is_ref(),
            is_intra: true,
            references: self.references(),
            bitstream: Vec::new(),
            slice_offsets: Vec::new(),
            sps,
            pps,
        };
        self.next_id += 1;
        self.current = Some(CurrentPicture { data, picture });
        Ok(())
    }

    /// The DPB's reference pictures (after the pic numbers are updated).
    fn references(&self) -> Vec<ReferencePicture> {
        let mut references = Vec::new();
        for entry in self.dpb.entries() {
            let reference = entry.pic.borrow();
            let Some(decoded) = entry.reference.filter(|_| reference.is_ref()) else {
                continue;
            };
            let kind = if *reference.reference() == Reference::LongTerm {
                ReferenceKind::LongTerm {
                    long_term_frame_idx: reference.long_term_frame_idx,
                }
            } else {
                ReferenceKind::ShortTerm {
                    frame_num: reference.frame_num,
                }
            };
            references.push(ReferencePicture {
                slot: decoded.slot,
                kind,
                order: OrderCounts {
                    top: reference.top_field_order_cnt,
                    bottom: reference.bottom_field_order_cnt,
                },
            });
        }

        references
    }

    /// Checks a picture's SPS and, when its format changed, outputs the
    /// old sequence and sizes the DPB for the new one.
    fn start_sequence(&mut self, sps: &Sps) -> Result<(), DecodeError> {
        if !sps.frame_mbs_only_flag {
            return Err(DecodeError::Unsupported("interlaced coding"));
        }
        if sps.chroma_format_idc != 1 || sps.separate_colour_plane_flag {
            return Err(DecodeError::Unsupported("chroma other than 4:2:0"));
        }
        if sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 {
            return Err(DecodeError::Unsupported("bit depths above 8"));
        }
        let format = SequenceFormat::from_sps(sps);
        if self.format == Some(format) {
            return Ok(());
        }
        self.drain();
        self.dpb
            .set_limits(format.max_dpb_frames, format.max_reorder_frames);
        self.dpb.set_interlaced(false);
        self.format = Some(format);
        Ok(())
    }

    /// A slot no DPB picture holds: neither a reference nor waiting for
    /// output.
    fn free_slot(&self) -> Result<DpbSlot, DecodeError> {
        let slot_count = self.slot_count().unwrap_or(1);
        let mut used = vec![false; slot_count];
        for entry in self.dpb.entries() {
            let held = entry.pic.borrow().is_ref() || entry.decoded_frame.is_some();
            if let Some(decoded) = entry.reference.filter(|_| held) {
                used[usize::from(decoded.slot.0)] = true;
            }
        }
        let free = used
            .iter()
            .position(|used| !used)
            .ok_or_else(|| DecodeError::InvalidStream("the DPB overflows".to_owned()))?;
        let free = u8::try_from(free).expect("a DPB has at most 17 slots");
        Ok(DpbSlot(free))
    }

    /// Hands the gathered picture to the decoder, then marks references
    /// and stores or outputs it (8.2.5, C.4.4, C.4.5).
    fn finish_picture(&mut self) -> Result<(), DecodeError> {
        let Some(CurrentPicture { mut data, picture }) = self.current.take() else {
            return Ok(());
        };
        let decoded = DecodedPicture {
            id: picture.id,
            slot: picture.slot,
            timestamp: picture.timestamp,
        };
        let sps = Rc::clone(&picture.sps);
        self.events.push_back(StreamEvent::Decode(picture));

        if data.is_ref() {
            reference_marking::mark(
                &mut self.dpb,
                &mut data,
                &sps,
                &mut self.max_long_term_frame_idx,
            )?;
            self.order.after_reference(&data);
        }
        self.order.after_picture(&data);
        if data.has_mmco_5 {
            // C.4.5.3: memory_management_control_operation 5 outputs all.
            self.drain();
        }
        for bumped in self.dpb.bump_as_needed(&data).into_iter().flatten() {
            self.output(bumped);
        }
        if data.is_ref() || self.dpb.has_empty_frame_buffer() {
            self.dpb
                .store_picture(data.into_rc(), Some(decoded))
                .map_err(|_| DecodeError::InvalidStream("the DPB overflows".to_owned()))?;
        } else {
            // C.4.5.2: a non-reference picture with no room is output now.
            self.output(decoded);
        }
        Ok(())
    }

    /// Outputs every picture in the DPB and empties it.
    fn drain(&mut self) {
        for drained in self.dpb.drain().into_iter().flatten() {
            self.output(drained);
        }
    }

    fn output(&mut self, decoded: DecodedPicture) {
        self.events.push_back(StreamEvent::Output {
            picture: decoded.id,
            slot: decoded.slot,
            timestamp: decoded.timestamp,
        });
    }
}
