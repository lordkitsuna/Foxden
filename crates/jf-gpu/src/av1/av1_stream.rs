//! The AV1 stream state: OBUs in, frames to decode and frames to output
//! out, with the eight reference frame slots (`RefFrame`) mapped to DPB
//! slots.

use std::collections::VecDeque;
use std::rc::Rc;

use cros_codecs::codec::av1::parser::BitDepth;
use cros_codecs::codec::av1::parser::FrameHeaderObu;
use cros_codecs::codec::av1::parser::FrameType;
use cros_codecs::codec::av1::parser::NUM_REF_FRAMES;
use cros_codecs::codec::av1::parser::ObuAction;
use cros_codecs::codec::av1::parser::ParsedObu;
use cros_codecs::codec::av1::parser::Parser;
use cros_codecs::codec::av1::parser::Profile;
use cros_codecs::codec::av1::parser::REFS_PER_FRAME;
use cros_codecs::codec::av1::parser::SequenceHeaderObu;
use cros_codecs::codec::av1::parser::TileGroupObu;

use crate::av1::av1_picture::Av1Picture;
use crate::av1::av1_picture::Av1Reference;
use crate::av1::av1_picture::Av1Tile;
use crate::av1::av1_picture::StreamEvent;
use crate::av1::metadata_obu;
use crate::av1::obu_framing::ObuFraming;
use crate::decode_error::DecodeError;
use crate::dpb_slot::DpbSlot;
use crate::film_grain::FilmGrain;
use crate::hdr_metadata::HdrMetadata;
use crate::picture_id::PictureId;

/// `OBU_TILE_GROUP`.
const TILE_GROUP_TYPE: u8 = 4;
/// `OBU_METADATA`.
const METADATA_TYPE: u8 = 5;
/// A temporal delimiter OBU.
const TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];
/// DPB slots: the eight reference frames and the frame being decoded.
const SLOT_COUNT: u8 = 9;

/// The AV1 stream state of one decode job: Main profile (4:2:0 at 8 or
/// 10 bits), operating point 0, OBUs in the low overhead format (as MP4,
/// Matroska and WebM carry them).
pub struct Av1Stream {
    parser: Parser,
    sequence: Option<Rc<SequenceHeaderObu>>,
    /// `RefFrame`: the decoded frame each reference slot holds.
    reference_frames: [Option<StoredFrame>; NUM_REF_FRAMES],
    current: Option<CurrentFrame>,
    /// The HDR10 metadata of the metadata OBUs so far.
    hdr: HdrMetadata,
    /// Whether a key frame came: frames before the first are dropped.
    started: bool,
    next_id: u64,
    events: VecDeque<StreamEvent>,
}

impl Default for Av1Stream {
    fn default() -> Self {
        let mut parser = Parser::default();
        // The parser takes its first data for Annex B if it can; a
        // temporal delimiter cannot be, which settles it on the low
        // overhead format.
        if let Ok(ObuAction::Process(obu)) = parser.read_obu(&TEMPORAL_DELIMITER) {
            let _delimiter = parser.parse_obu(obu);
        }
        Self {
            parser,
            sequence: None,
            reference_frames: [None; NUM_REF_FRAMES],
            current: None,
            hdr: HdrMetadata::default(),
            started: false,
            next_id: 0,
            events: VecDeque::new(),
        }
    }
}

/// A decoded frame in a reference slot.
#[derive(Debug, Clone, Copy)]
struct StoredFrame {
    id: PictureId,
    reference: Av1Reference,
}

/// The frame whose tile groups are being gathered.
struct CurrentFrame {
    picture: Av1Picture,
    /// `NumTiles`.
    tile_count: usize,
}

impl Av1Stream {
    /// An empty stream state, waiting for the first sequence header.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds whole OBUs (a demuxed sample: one temporal unit, or a whole
    /// stream). `timestamp` goes with the frames they hold and show.
    pub fn push(&mut self, timestamp: u64, data: &[u8]) -> Result<(), DecodeError> {
        let mut rest = data;
        while !rest.is_empty() {
            let as_given = ObuFraming::read(rest)?;
            let obu = as_given.with_size_field(rest);
            // The framing of the OBU with its size field.
            let sized = ObuFraming::read(&obu)?;
            self.obu(timestamp, sized, &obu)?;
            rest = &rest[as_given.length..];
        }
        Ok(())
    }

    /// Ends the stream: a frame still missing tiles is an error.
    pub fn finish(&mut self) -> Result<(), DecodeError> {
        match self.current.take() {
            Some(_) => Err(DecodeError::InvalidStream(
                "the stream ends inside a frame".to_owned(),
            )),
            None => Ok(()),
        }
    }

    /// The next thing to do, in order.
    pub fn next_event(&mut self) -> Option<StreamEvent> {
        self.events.pop_front()
    }

    /// How many DPB slots the decoder needs, once a sequence started.
    pub fn slot_count(&self) -> Option<usize> {
        self.sequence.as_ref().map(|_| usize::from(SLOT_COUNT))
    }

    fn obu(&mut self, timestamp: u64, framing: ObuFraming, data: &[u8]) -> Result<(), DecodeError> {
        if framing.kind == TILE_GROUP_TYPE && self.current.is_none() {
            // The parser would underflow counting its tiles.
            return Err(DecodeError::InvalidStream(
                "a tile group without its frame header".to_owned(),
            ));
        }
        if framing.kind == METADATA_TYPE {
            metadata_obu::read(&data[framing.payload_start..framing.length], &mut self.hdr);
            return Ok(());
        }
        let action = self
            .parser
            .read_obu(data)
            .map_err(DecodeError::InvalidStream)?;
        let ObuAction::Process(obu) = action else {
            // Not in operating point 0.
            return Ok(());
        };
        match self
            .parser
            .parse_obu(obu)
            .map_err(DecodeError::InvalidStream)?
        {
            ParsedObu::SequenceHeader(sequence) => self.sequence_header(sequence),
            ParsedObu::FrameHeader(header) => {
                if self.current.is_none() {
                    self.frame_header(timestamp, header, data)?;
                }
                // Otherwise a copy of the current frame's header.
                Ok(())
            }
            ParsedObu::TileGroup(group) => {
                let current = self
                    .current
                    .as_mut()
                    .expect("a tile group is parsed only within a frame");
                let start = current.picture.bitstream.len() + framing.payload_start;
                current.picture.bitstream.extend_from_slice(data);
                self.tile_group(&group, start)
            }
            ParsedObu::Frame(frame) => {
                if self.current.is_some() {
                    return Err(DecodeError::InvalidStream(
                        "a frame OBU inside a frame".to_owned(),
                    ));
                }
                let start = framing.payload_start + frame.header.header_bytes;
                self.frame_header(timestamp, frame.header, data)?;
                self.tile_group(&frame.tile_group, start)
            }
            ParsedObu::TileList => Err(DecodeError::Unsupported("large scale tile AV1")),
            _ => Ok(()),
        }
    }

    fn sequence_header(&mut self, sequence: Rc<SequenceHeaderObu>) -> Result<(), DecodeError> {
        if sequence.seq_profile != Profile::Profile0 {
            return Err(DecodeError::Unsupported("AV1 profiles other than Main"));
        }
        if sequence.color_config.mono_chrome {
            return Err(DecodeError::Unsupported("monochrome AV1"));
        }
        if sequence.bit_depth == BitDepth::Depth12 {
            return Err(DecodeError::Unsupported("12 bit AV1"));
        }
        let points = usize::try_from(sequence.operating_points_cnt_minus_1).unwrap_or(usize::MAX);
        let with_decoder_model = sequence
            .operating_points
            .iter()
            .take(points.saturating_add(1))
            .any(|point| point.decoder_model_present_for_this_op);
        if sequence.decoder_model_info_present_flag && with_decoder_model {
            // cros-codecs' parser panics on the frame headers'
            // `buffer_removal_time`.
            return Err(DecodeError::Unsupported("AV1 decoder model parameters"));
        }
        self.sequence = Some(sequence);
        Ok(())
    }

    /// Starts gathering `header`'s frame, or shows an existing one.
    /// `data` is the OBU that held it.
    fn frame_header(
        &mut self,
        timestamp: u64,
        header: FrameHeaderObu,
        data: &[u8],
    ) -> Result<(), DecodeError> {
        if header.show_existing_frame {
            return self.show_existing_frame(timestamp, &header);
        }
        let sequence = self.sequence.clone().ok_or_else(|| {
            DecodeError::InvalidStream("a frame before the sequence header".to_owned())
        })?;
        let tile_info = &header.tile_info;
        let tile_count = usize::try_from(tile_info.tile_cols * tile_info.tile_rows)
            .map_err(|_| DecodeError::InvalidStream("too many tiles".to_owned()))?;
        let id = PictureId(self.next_id);
        self.next_id += 1;
        let picture = Av1Picture {
            id,
            timestamp,
            slot: self.free_slot(),
            references: Vec::new(),
            reference_slots: [None; REFS_PER_FRAME],
            bitstream: data.to_vec(),
            frame_header_offset: 0,
            tiles: Vec::with_capacity(tile_count),
            hdr: self.hdr,
            header: Box::new(header),
            sequence,
        };
        self.current = Some(CurrentFrame {
            picture,
            tile_count,
        });
        Ok(())
    }

    /// Adds `group`'s tiles, whose data starts at `start` in the current
    /// frame's bitstream; the last tile completes the frame.
    fn tile_group(&mut self, group: &TileGroupObu<'_>, start: usize) -> Result<(), DecodeError> {
        let current = self.current.as_mut().ok_or_else(|| {
            DecodeError::InvalidStream("a tile group without its frame header".to_owned())
        })?;
        for tile in &group.tiles {
            let offset = u32::try_from(start)
                .ok()
                .and_then(|start| start.checked_add(tile.tile_offset))
                .ok_or_else(|| DecodeError::InvalidStream("a frame over 4 GiB".to_owned()))?;
            current.picture.tiles.push(Av1Tile {
                offset,
                size: tile.tile_size,
            });
        }
        let last = usize::try_from(group.tg_end).unwrap_or(usize::MAX);
        if last.saturating_add(1) < current.tile_count {
            return Ok(());
        }
        if current.picture.tiles.len() != current.tile_count {
            return Err(DecodeError::InvalidStream(format!(
                "a frame of {} tiles with {}",
                current.tile_count,
                current.picture.tiles.len()
            )));
        }
        let CurrentFrame { picture, .. } = self
            .current
            .take()
            .expect("the frame being gathered was just borrowed");
        self.finish_frame(picture)
    }

    /// Hands on a complete frame and refreshes the reference slots
    /// (7.20).
    fn finish_frame(&mut self, mut picture: Av1Picture) -> Result<(), DecodeError> {
        self.parser
            .ref_frame_update(&picture.header)
            .map_err(DecodeError::InvalidStream)?;
        let frame_type = picture.header.frame_type;
        if !self.started && frame_type != FrameType::KeyFrame {
            // Decoding starts at a key frame.
            return Ok(());
        }
        self.started = true;
        if !matches!(frame_type, FrameType::KeyFrame | FrameType::IntraOnlyFrame) {
            for (name, index) in picture.header.ref_frame_idx.iter().enumerate() {
                let stored = self.reference_frames[usize::from(*index)].ok_or_else(|| {
                    DecodeError::InvalidStream(format!(
                        "{:?} refers to empty slot {index}",
                        picture.id
                    ))
                })?;
                picture.reference_slots[name] = Some(stored.reference.slot);
                if !picture
                    .references
                    .iter()
                    .any(|reference| reference.slot == stored.reference.slot)
                {
                    picture.references.push(stored.reference);
                }
            }
        }
        let stored = StoredFrame {
            id: picture.id,
            reference: picture.as_reference(),
        };
        for (index, slot) in self.reference_frames.iter_mut().enumerate() {
            if picture.header.refresh_frame_flags & (1 << index) != 0 {
                *slot = Some(stored);
            }
        }
        let output = picture.is_shown().then_some(StreamEvent::Output {
            picture: picture.id,
            slot: picture.slot,
            timestamp: picture.timestamp,
            film_grain: film_grain(&picture.header),
        });
        self.events
            .push_back(StreamEvent::Decode(Box::new(picture)));
        self.events.extend(output);
        Ok(())
    }

    /// Outputs the frame in slot `frame_to_show_map_idx`; a key frame
    /// shown so refreshes every slot (7.21).
    fn show_existing_frame(
        &mut self,
        timestamp: u64,
        header: &FrameHeaderObu,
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
        self.parser
            .ref_frame_update(header)
            .map_err(DecodeError::InvalidStream)?;
        if stored.reference.frame_type == FrameType::KeyFrame {
            self.reference_frames = [Some(stored); NUM_REF_FRAMES];
        }
        self.events.push_back(StreamEvent::Output {
            picture: stored.id,
            slot: stored.reference.slot,
            timestamp,
            film_grain: film_grain(header),
        });
        Ok(())
    }

    /// The lowest DPB slot no reference slot holds.
    fn free_slot(&self) -> DpbSlot {
        (0..SLOT_COUNT)
            .map(DpbSlot)
            .find(|slot| {
                !self
                    .reference_frames
                    .iter()
                    .flatten()
                    .any(|stored| stored.reference.slot == *slot)
            })
            .expect("eight reference frames leave one of nine slots free")
    }
}

/// The grain `header` (as shown) applies.
fn film_grain(header: &FrameHeaderObu) -> Option<Box<FilmGrain>> {
    FilmGrain::from_av1(&header.film_grain_params).map(Box::new)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use cros_codecs::codec::av1::parser::BitDepth;
    use cros_codecs::codec::av1::parser::Profile;
    use cros_codecs::codec::av1::parser::SequenceHeaderObu;

    use super::Av1Stream;
    use crate::decode_error::DecodeError;

    fn check(sequence: SequenceHeaderObu) -> Result<(), DecodeError> {
        Av1Stream::new().sequence_header(Rc::new(sequence))
    }

    #[test]
    fn main_profile_at_8_and_10_bits_is_taken() {
        assert_eq!(check(SequenceHeaderObu::default()), Ok(()));
        let sequence = SequenceHeaderObu {
            bit_depth: BitDepth::Depth10,
            ..SequenceHeaderObu::default()
        };
        assert_eq!(check(sequence), Ok(()));
    }

    #[test]
    fn other_sequences_are_declined() {
        let sequence = SequenceHeaderObu {
            seq_profile: Profile::Profile1,
            ..SequenceHeaderObu::default()
        };
        assert_eq!(
            check(sequence),
            Err(DecodeError::Unsupported("AV1 profiles other than Main"))
        );
        let mut sequence = SequenceHeaderObu::default();
        sequence.color_config.mono_chrome = true;
        assert_eq!(
            check(sequence),
            Err(DecodeError::Unsupported("monochrome AV1"))
        );
        let mut sequence = SequenceHeaderObu {
            decoder_model_info_present_flag: true,
            ..SequenceHeaderObu::default()
        };
        sequence.operating_points[0].decoder_model_present_for_this_op = true;
        assert_eq!(
            check(sequence),
            Err(DecodeError::Unsupported("AV1 decoder model parameters"))
        );
    }
}
