//! `HevcStream`: the HEVC decoding process apart from the pixels. It
//! parses the parameter sets and slice segment headers, gathers each
//! picture's slice segments, computes picture order counts, derives the
//! reference picture sets, keeps the decoded picture buffer and decides
//! the output order (HEVC 8.1.3, 8.3 and C.5.2). The Vulkan decoder only
//! follows its events.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Cursor;
use std::rc::Rc;

use cros_codecs::codec::h265::dpb::Dpb;
use cros_codecs::codec::h265::dpb::DpbEntry;
use cros_codecs::codec::h265::parser::Nalu;
use cros_codecs::codec::h265::parser::NaluType;
use cros_codecs::codec::h265::parser::Parser;
use cros_codecs::codec::h265::parser::Slice;
use cros_codecs::codec::h265::parser::SliceHeader;
use cros_codecs::codec::h265::parser::Sps;
use cros_codecs::codec::h265::picture::PictureData;
use cros_codecs::codec::h265::picture::Reference;

use crate::decode_error::DecodeError;
use crate::dpb_slot::DpbSlot;
use crate::hdr_metadata::HdrMetadata;
use crate::hevc::hdr_messages;
use crate::hevc::hevc_picture::HevcPicture;
use crate::hevc::hevc_picture::HevcReference;
use crate::hevc::hevc_picture::StreamEvent;
use crate::hevc::reference_picture_set;
use crate::picture_id::PictureId;

/// The three-byte Annex B start code each slice segment is copied with.
const START_CODE: [u8; 3] = [0, 0, 1];
/// The first `nal_unit_type` H.265 leaves unspecified (48..=63; Dolby
/// Vision RPUs are 62, profile 7's enhancement layer in one track 63):
/// the decoding process ignores them (7.4.2.2), and cros-codecs' parser
/// rejects them.
const FIRST_UNSPECIFIED_TYPE: u8 = 48;

/// The HEVC stream state of one decode job: 4:2:0 at 8 or 10 bits, the
/// base layer only.
pub struct HevcStream {
    parser: Parser,
    dpb: Dpb<DecodedPicture>,
    /// What the decoded picture buffer is sized for.
    format: Option<SequenceFormat>,
    current: Option<CurrentPicture>,
    /// The picture being skipped (a RASL picture after an IRAP picture
    /// decoding starts at): its further slice segments are dropped too.
    skipping: bool,
    /// The independent slice segment header dependent segments copy.
    last_independent: Option<SliceHeader>,
    /// The HDR10 metadata of the SEI messages so far.
    hdr: HdrMetadata,
    /// `prevTid0Pic` (8.3.1).
    previous_tid0: Option<PictureData>,
    start: DecodingStart,
    /// PPSs that came before their SPS, parsed again after each SPS.
    pending_pps: Vec<Nalu<'static>>,
    next_id: u64,
    events: VecDeque<StreamEvent>,
}

impl Default for HevcStream {
    fn default() -> Self {
        Self {
            parser: Parser::default(),
            dpb: Dpb::default(),
            format: None,
            current: None,
            skipping: false,
            last_independent: None,
            hdr: HdrMetadata::default(),
            previous_tid0: None,
            start: DecodingStart {
                first_in_bitstream: true,
                first_after_end_of_sequence: true,
                irap_no_rasl_output: false,
            },
            pending_pps: Vec::new(),
            next_id: 0,
            events: VecDeque::new(),
        }
    }
}

/// Where the next picture stands relative to the starts of the
/// bitstream and of coded video sequences (8.1.3).
#[derive(Debug, Clone, Copy)]
struct DecodingStart {
    first_in_bitstream: bool,
    first_after_end_of_sequence: bool,
    /// `NoRaslOutputFlag` of the last IRAP picture.
    irap_no_rasl_output: bool,
}

/// A decoded picture as the DPB holds it.
#[derive(Debug, Clone, Copy)]
struct DecodedPicture {
    id: PictureId,
    slot: DpbSlot,
    timestamp: u64,
}

/// The picture whose slice segments are being gathered.
struct CurrentPicture {
    data: PictureData,
    picture: HevcPicture,
}

/// The SPS values a change of which starts a new sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SequenceFormat {
    width: u16,
    height: u16,
    bit_depth: u8,
    /// `sps_max_dec_pic_buffering_minus1 + 1` of the highest sub-layer:
    /// the DPB's size, the current picture included.
    max_dec_pic_buffering: usize,
}

impl SequenceFormat {
    fn from_sps(sps: &Sps) -> Self {
        let highest = usize::from(sps.max_sub_layers_minus1);
        Self {
            width: sps.width(),
            height: sps.height(),
            bit_depth: sps.bit_depth_luma_minus8 + 8,
            max_dec_pic_buffering: usize::from(sps.max_dec_pic_buffering_minus1[highest]) + 1,
        }
    }
}

impl HevcStream {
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
            let kind = data.get(header).map_or(0, |byte| (byte >> 1) & 0x3F);
            if kind >= FIRST_UNSPECIFIED_TYPE {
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
    /// DPB's pictures, the one being decoded among them, and one spare.
    /// Each picture keeps its own sequence's count
    /// (`HevcPicture::slot_count`).
    pub fn slot_count(&self) -> Option<usize> {
        self.format.map(|format| format.max_dec_pic_buffering + 1)
    }

    fn nal_unit(&mut self, timestamp: u64, nalu: Nalu<'_>) -> Result<(), DecodeError> {
        if nalu.header.nuh_layer_id > 0 {
            // Other layers (scalable or multi-view extensions).
            return Ok(());
        }
        match nalu.header.type_ {
            NaluType::TrailN
            | NaluType::TrailR
            | NaluType::TsaN
            | NaluType::TsaR
            | NaluType::StsaN
            | NaluType::StsaR
            | NaluType::RadlN
            | NaluType::RadlR
            | NaluType::RaslN
            | NaluType::RaslR
            | NaluType::BlaWLp
            | NaluType::BlaWRadl
            | NaluType::BlaNLp
            | NaluType::IdrWRadl
            | NaluType::IdrNLp
            | NaluType::CraNut => self.slice_segment(timestamp, nalu),
            // 7.4.2.4.4: parameter sets and prefix SEI may also come
            // between the slice segments of one picture (they only may not
            // follow its last one: a decoding unit information SEI precedes
            // each decoding unit), so the next picture's first slice
            // segment completes the current one. The picture took its
            // parameter sets and HDR metadata when it began.
            NaluType::VpsNut | NaluType::SpsNut | NaluType::PpsNut => self.parameter_set(nalu),
            NaluType::AudNut => self.finish_picture(),
            NaluType::PrefixSeiNut => {
                hdr_messages::read(nalu.as_ref(), &mut self.hdr);
                Ok(())
            }
            NaluType::EosNut => {
                self.finish_picture()?;
                self.start.first_after_end_of_sequence = true;
                Ok(())
            }
            NaluType::EobNut => {
                self.finish_picture()?;
                self.start.first_in_bitstream = true;
                Ok(())
            }
            // Suffix SEI, filler and reserved types.
            _ => Ok(()),
        }
    }

    /// Parses a VPS, SPS or PPS. A PPS whose SPS has not come yet waits
    /// for it.
    fn parameter_set(&mut self, nalu: Nalu<'_>) -> Result<(), DecodeError> {
        match nalu.header.type_ {
            NaluType::VpsNut => {
                self.parser
                    .parse_vps(&nalu)
                    .map_err(DecodeError::InvalidStream)?;
            }
            NaluType::SpsNut => {
                self.parser
                    .parse_sps(&nalu)
                    .map_err(DecodeError::InvalidStream)?;
                for pps in std::mem::take(&mut self.pending_pps) {
                    if self.parser.parse_pps(&pps).is_err() {
                        self.pending_pps.push(pps);
                    }
                }
            }
            NaluType::PpsNut => {
                if self.parser.parse_pps(&nalu).is_err() {
                    self.pending_pps.push(nalu.into_owned());
                }
            }
            _ => unreachable!("only parameter sets come here"),
        }
        Ok(())
    }

    fn slice_segment(&mut self, timestamp: u64, nalu: Nalu<'_>) -> Result<(), DecodeError> {
        let mut slice = self
            .parser
            .parse_slice_header(nalu)
            .map_err(DecodeError::InvalidStream)?;
        if slice.header.dependent_slice_segment_flag {
            let independent = self.last_independent.clone().ok_or_else(|| {
                DecodeError::InvalidStream("a dependent slice segment comes first".to_owned())
            })?;
            slice
                .replace_header(independent)
                .map_err(DecodeError::InvalidStream)?;
        } else {
            self.last_independent = Some(slice.header.clone());
        }
        if slice.header.first_slice_segment_in_pic_flag {
            self.finish_picture()?;
            self.skipping = false;
            self.begin_picture(timestamp, &slice)?;
        }
        if self.skipping {
            return Ok(());
        }
        let current = self.current.as_mut().ok_or_else(|| {
            DecodeError::InvalidStream("a slice segment without its picture's first".to_owned())
        })?;
        let picture = &mut current.picture;
        let offset = u32::try_from(picture.bitstream.len())
            .map_err(|_| DecodeError::InvalidStream("a picture over 4 GiB".to_owned()))?;
        picture.slice_offsets.push(offset);
        picture.bitstream.extend_from_slice(&START_CODE);
        picture.bitstream.extend_from_slice(slice.nalu.as_ref());
        Ok(())
    }

    /// Starts the picture of `slice`: its order count, its reference
    /// picture set, the pictures output before it and the slot it is
    /// decoded into (8.1.3, 8.3.1, 8.3.2, C.5.2.2).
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
        let sps = Rc::clone(&pps.sps);
        self.start_sequence(&sps)?;

        let max_lsb = 1_i32 << (u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4);
        let data = PictureData::new_from_slice(
            slice,
            self.start.first_in_bitstream,
            self.start.first_after_end_of_sequence,
            self.previous_tid0.as_ref(),
            max_lsb,
        );
        let first_in_bitstream = self.start.first_in_bitstream;
        self.start.first_in_bitstream = false;
        self.start.first_after_end_of_sequence = false;
        let nalu_type = data.nalu_type;
        if nalu_type.is_irap() {
            self.start.irap_no_rasl_output = data.no_rasl_output_flag;
        } else if nalu_type.is_rasl() && self.start.irap_no_rasl_output {
            // 8.1.3: the leading pictures of the IRAP picture decoding
            // starts at may refer to pictures before it; they are neither
            // decoded nor output.
            self.skipping = true;
            return Ok(());
        }

        let set = reference_picture_set::derive(&mut self.dpb, header, &sps, &data)?;
        self.output_before_decoding(&data, &sps, first_in_bitstream);

        let slots = |entries: &[DpbEntry<DecodedPicture>]| -> Vec<DpbSlot> {
            entries.iter().map(|entry| entry.1.slot).collect()
        };
        let picture = HevcPicture {
            id: PictureId(self.next_id),
            timestamp,
            slot: self.free_slot()?,
            slot_count: self.slot_count().unwrap_or(1),
            order: data.pic_order_cnt_val,
            is_irap: nalu_type.is_irap(),
            is_idr: nalu_type.is_idr(),
            references: self.references(),
            st_curr_before: slots(&set.st_curr_before),
            st_curr_after: slots(&set.st_curr_after),
            lt_curr: slots(&set.lt_curr),
            bitstream: Vec::new(),
            slice_offsets: Vec::new(),
            hdr: self.hdr,
            header: Box::new(header.clone()),
            sps,
            pps,
        };
        self.next_id += 1;
        self.current = Some(CurrentPicture { data, picture });
        Ok(())
    }

    /// C.5.2.2: an IRAP picture starting a new coded video sequence
    /// (not the bitstream's first) outputs or drops everything before
    /// it; any other picture outputs pictures until the DPB has room.
    fn output_before_decoding(&mut self, data: &PictureData, sps: &Sps, first_in_bitstream: bool) {
        if data.nalu_type.is_irap() && data.no_rasl_output_flag && !first_in_bitstream {
            if data.no_output_of_prior_pics_flag {
                self.dpb.clear();
            } else {
                self.drain();
            }
            return;
        }
        self.dpb.remove_unused();
        while self.dpb.needs_bumping(sps) {
            let Some(bumped) = self.dpb.bump(false) else {
                break;
            };
            self.output(bumped.1);
        }
    }

    /// The DPB's pictures still marked as references.
    fn references(&self) -> Vec<HevcReference> {
        let mut references = Vec::new();
        for entry in self.dpb.entries() {
            let picture = entry.0.borrow();
            if picture.is_ref() {
                references.push(HevcReference {
                    slot: entry.1.slot,
                    order: picture.pic_order_cnt_val,
                    long_term: *picture.reference() == Reference::LongTerm,
                });
            }
        }
        references
    }

    /// Checks a picture's SPS and, when its format changed, outputs the
    /// old sequence and sizes the DPB for the new one.
    fn start_sequence(&mut self, sps: &Sps) -> Result<(), DecodeError> {
        if sps.chroma_format_idc != 1 || sps.separate_colour_plane_flag {
            return Err(DecodeError::Unsupported("chroma other than 4:2:0"));
        }
        if sps.bit_depth_luma_minus8 > 2 || sps.bit_depth_chroma_minus8 != sps.bit_depth_luma_minus8
        {
            return Err(DecodeError::Unsupported("bit depths other than 8 or 10"));
        }
        let format = SequenceFormat::from_sps(sps);
        if self.format == Some(format) {
            return Ok(());
        }
        self.drain();
        self.dpb.set_max_num_pics(format.max_dec_pic_buffering);
        self.format = Some(format);
        Ok(())
    }

    /// A slot no DPB picture holds.
    fn free_slot(&self) -> Result<DpbSlot, DecodeError> {
        let slot_count = self.slot_count().unwrap_or(1);
        let mut used = vec![false; slot_count];
        for entry in self.dpb.entries() {
            if let Some(used) = used.get_mut(usize::from(entry.1.slot.0)) {
                *used = true;
            }
        }
        let free = used
            .iter()
            .position(|used| !used)
            .ok_or_else(|| DecodeError::InvalidStream("the DPB overflows".to_owned()))?;
        let free = u8::try_from(free).expect("a DPB has at most 17 slots");
        Ok(DpbSlot(free))
    }

    /// Hands the gathered picture to the decoder, then stores it and
    /// outputs what no longer fits the reorder limits (C.5.2.3).
    fn finish_picture(&mut self) -> Result<(), DecodeError> {
        let Some(CurrentPicture { data, picture }) = self.current.take() else {
            return Ok(());
        };
        let decoded = DecodedPicture {
            id: picture.id,
            slot: picture.slot,
            timestamp: picture.timestamp,
        };
        let sps = Rc::clone(&picture.sps);
        self.events
            .push_back(StreamEvent::Decode(Box::new(picture)));
        if data.valid_for_prev_tid0_pic {
            self.previous_tid0 = Some(data.clone());
        }
        self.dpb
            .store_picture(Rc::new(RefCell::new(data)), decoded)
            .map_err(DecodeError::InvalidStream)?;
        while self.dpb.needs_additional_bumping(&sps) {
            let Some(bumped) = self.dpb.bump(false) else {
                break;
            };
            self.output(bumped.1);
        }
        Ok(())
    }

    /// Outputs every picture still waiting and empties the DPB.
    fn drain(&mut self) {
        for drained in self.dpb.drain() {
            self.output(drained.1);
        }
        self.dpb.clear();
    }

    fn output(&mut self, decoded: DecodedPicture) {
        self.events.push_back(StreamEvent::Output {
            picture: decoded.id,
            slot: decoded.slot,
            timestamp: decoded.timestamp,
        });
    }
}
