//! The AV1 stream state against jellyfin-ffmpeg's view of the fixture
//! streams (scripts/gen-video-fixtures.sh): one frame output per
//! temporal unit, in order, from a slot nothing overwrote, with every
//! reference a frame uses still in its slot.

use foxden_gpu::DecodeError;
use foxden_gpu::av1::Av1Picture;
use foxden_gpu::av1::Av1Stream;
use foxden_gpu::av1::DpbSlot;
use foxden_gpu::av1::PictureId;
use foxden_gpu::av1::StreamEvent;
use std::collections::HashMap;

use crate::common;

/// `OBU_SEQUENCE_HEADER`.
const SEQUENCE_HEADER: u8 = 1;
/// `OBU_FRAME`.
const FRAME: u8 = 6;
/// `KEY_FRAME`, `INTRA_ONLY_FRAME` as `frame_type` numbers them.
const KEY_FRAME: u32 = 0;
const INTRA_ONLY_FRAME: u32 = 2;

/// What feeding temporal units through the stream state produced.
struct Run {
    decoded: Vec<Av1Picture>,
    /// The timestamps of the output frames, in output order.
    output: Vec<u64>,
}

/// Checks `picture`'s references against what the slots hold:
/// `hints` maps each slot to the order hint of the frame in it.
fn check_references(picture: &Av1Picture, hints: &HashMap<DpbSlot, u32>) {
    for reference in &picture.references {
        assert_ne!(
            reference.slot, picture.slot,
            "{:?} overwrites a reference",
            picture.id
        );
        assert_eq!(
            hints.get(&reference.slot),
            Some(&reference.order_hint),
            "{:?}: a reference is not in its slot",
            picture.id
        );
    }
    for slot in picture.reference_slots.iter().flatten() {
        assert!(
            picture
                .references
                .iter()
                .any(|reference| reference.slot == *slot),
            "{:?} uses slot {slot:?}, which is not a reference",
            picture.id
        );
    }
    for tile in &picture.tiles {
        let end = usize::try_from(tile.offset + tile.size).expect("an end");
        assert!(
            end <= picture.bitstream.len(),
            "{:?}: tile end {end} past {}",
            picture.id,
            picture.bitstream.len()
        );
        assert!(
            tile.offset > picture.frame_header_offset,
            "{:?}: tile at {} before the frame header",
            picture.id,
            tile.offset
        );
    }
}

/// Feeds `units`, each with its timestamp, and follows the events as a
/// decoder would, checking that no output slot was overwritten.
fn run_units(units: &[&[u8]], timestamps: &[u64]) -> Result<Run, DecodeError> {
    let mut stream = Av1Stream::new();
    for (unit, timestamp) in units.iter().zip(timestamps) {
        stream.push(*timestamp, unit)?;
    }
    stream.finish()?;
    assert_eq!(stream.slot_count(), Some(9), "eight references and one");

    let mut decoded = Vec::new();
    let mut output = Vec::new();
    let mut slots: HashMap<DpbSlot, PictureId> = HashMap::new();
    let mut hints: HashMap<DpbSlot, u32> = HashMap::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                assert!(picture.slot.0 < 9, "slot {:?} out of range", picture.slot);
                check_references(&picture, &hints);
                slots.insert(picture.slot, picture.id);
                hints.insert(picture.slot, picture.header().order_hint);
                decoded.push(*picture);
            }
            StreamEvent::Output {
                picture,
                slot,
                timestamp,
                ..
            } => {
                assert_eq!(
                    slots.get(&slot),
                    Some(&picture),
                    "slot {slot:?} was overwritten"
                );
                output.push(timestamp);
            }
        }
    }
    Ok(Run { decoded, output })
}

fn fixture_timestamps(name: &str) -> Vec<u64> {
    common::packet_timestamps(name)
        .into_iter()
        .map(|pts| u64::try_from(pts).expect("a positive pts"))
        .collect()
}

/// Feeds the fixture a temporal unit at a time and checks the output
/// order: one frame per temporal unit, with its timestamp.
fn check_order(name: &str) -> Run {
    let data = std::fs::read(common::fixture(name, "obu")).expect("fixture stream");
    let units = common::temporal_units(&data);
    let timestamps = fixture_timestamps(name);
    assert_eq!(units.len(), timestamps.len(), "{name}: temporal units");
    let run = run_units(&units, &timestamps).expect("the stream decodes");
    assert_eq!(run.output, timestamps, "{name}: output order");
    run
}

fn frame_type(picture: &Av1Picture) -> u32 {
    picture.header().frame_type as u32
}

#[test]
fn hidden_frames_are_shown_later() {
    let run = check_order("av1_main");
    assert_eq!(frame_type(&run.decoded[0]), KEY_FRAME);
    let hidden = run
        .decoded
        .iter()
        .filter(|picture| !picture.is_shown())
        .count();
    assert!(hidden > 0, "hidden frames");
    // Each hidden frame is shown by a temporal unit of its own.
    assert_eq!(run.decoded.len(), 24, "frames decoded");
    let most = run
        .decoded
        .iter()
        .map(|picture| picture.references.len())
        .max()
        .unwrap_or(0);
    assert!(most >= 3, "references used: {most}");
    for picture in &run.decoded {
        assert_eq!(
            picture.frame_header_offset, 0,
            "{:?}: frame header offset",
            picture.id
        );
        assert_eq!(picture.tiles.len(), 1, "{:?}", picture.id);
    }
}

#[test]
fn main10_orders() {
    let run = check_order("av1_main10");
    assert!(
        run.decoded[0].sequence().color_config.high_bitdepth,
        "av1_main10 is 10 bit"
    );
}

#[test]
fn the_tiles_of_a_frame_are_gathered() {
    let run = check_order("av1_tiles");
    for picture in &run.decoded {
        assert_eq!(picture.tiles.len(), 4, "{:?}", picture.id);
        for pair in picture.tiles.windows(2) {
            // The next tile's `tile_size_minus_1` (1 to 4 bytes) between;
            // the last tile of a tile group has none.
            let gap = pair[1].offset - (pair[0].offset + pair[0].size);
            assert!(gap <= 4, "tiles in a row: {gap}");
        }
    }
}

#[test]
fn key_frames_and_intra_only_frames_order() {
    let run = check_order("av1_keyframes");
    let key_frames = run
        .decoded
        .iter()
        .filter(|picture| frame_type(picture) == KEY_FRAME)
        .count();
    assert!(key_frames >= 3, "key frames: {key_frames}");

    let run = check_order("av1_intra_only");
    let intra_only = run
        .decoded
        .iter()
        .filter(|picture| frame_type(picture) == INTRA_ONLY_FRAME)
        .count();
    assert!(intra_only > 0, "intra-only frames");
}

#[test]
fn overlays_film_grain_and_restoration_order() {
    let run = check_order("av1_overlay");
    assert!(
        run.decoded.len() > 24,
        "overlay frames: {}",
        run.decoded.len()
    );
    let run = check_order("av1_film_grain");
    assert!(
        run.decoded[0].header().film_grain_params.apply_grain,
        "film grain applied"
    );
    check_order("av1_restoration");
}

#[test]
fn samples_without_a_last_size_field_decode_alike() {
    let name = "av1_main";
    let data = std::fs::read(common::fixture(name, "obu")).expect("fixture stream");
    let units = common::temporal_units(&data);
    let mut stripped: Vec<Vec<u8>> = Vec::new();
    for unit in &units {
        let obus = common::obus(unit);
        let last = obus.last().expect("an OBU");
        let mut sample = unit[..last.start].to_vec();
        // The header without `obu_has_size_field`, then the payload.
        sample.push(unit[last.start] & !0x02);
        let mut payload = last.start + 1;
        while unit[payload] & 0x80 != 0 {
            payload += 1;
        }
        sample.extend_from_slice(&unit[payload + 1..last.end]);
        stripped.push(sample);
    }
    let samples: Vec<&[u8]> = stripped.iter().map(Vec::as_slice).collect();
    let timestamps = fixture_timestamps(name);
    let expected = run_units(&units, &timestamps).expect("the stream decodes");
    let actual = run_units(&samples, &timestamps).expect("the samples decode");
    assert_eq!(actual.output, expected.output, "output order");
    for (actual, expected) in actual.decoded.iter().zip(&expected.decoded) {
        assert_eq!(actual.bitstream, expected.bitstream, "{:?}", actual.id);
        assert_eq!(actual.tiles, expected.tiles, "{:?}", actual.id);
    }
}

#[test]
fn decoding_from_a_later_key_frame() {
    let name = "av1_keyframes";
    let data = std::fs::read(common::fixture(name, "obu")).expect("fixture stream");
    let units = common::temporal_units(&data);
    let timestamps = fixture_timestamps(name);
    let sequence_header = common::obus(&data)
        .into_iter()
        .find(|obu| obu.kind == SEQUENCE_HEADER)
        .expect("a sequence header");
    let mut first = data[sequence_header.start..sequence_header.end].to_vec();
    first.extend_from_slice(units[8]);
    let mut cut: Vec<&[u8]> = vec![&first];
    cut.extend_from_slice(&units[9..]);
    let run = run_units(&cut, &timestamps[8..]).expect("the cut stream decodes");
    assert_eq!(
        frame_type(&run.decoded[0]),
        KEY_FRAME,
        "starts at the key frame"
    );
    assert_eq!(run.output, timestamps[8..]);
}

#[test]
fn a_tile_group_without_a_frame_header_is_an_error() {
    let mut stream = Av1Stream::new();
    let error = stream.push(0, &[0x22, 0x01, 0x00]).err();
    assert!(
        matches!(error, Some(DecodeError::InvalidStream(_))),
        "{error:?}"
    );
}

/// av1_tiles up to the end of its first frame OBU (a key frame of four
/// tiles), and where in it the first tile's `tile_size_minus_1` is.
struct TiledFrame {
    data: Vec<u8>,
    size_field: usize,
    size_bytes: usize,
}

fn first_tiled_frame() -> TiledFrame {
    let stream_data = std::fs::read(common::fixture("av1_tiles", "obu")).expect("fixture stream");
    let frame = common::obus(&stream_data)
        .into_iter()
        .find(|obu| obu.kind == FRAME)
        .expect("a frame OBU");
    let data = stream_data[..frame.end].to_vec();
    let mut stream = Av1Stream::new();
    stream.push(0, &data).expect("the first frame parses");
    let Some(StreamEvent::Decode(picture)) = stream.next_event() else {
        panic!("the first frame is decoded");
    };
    assert_eq!(picture.tiles.len(), 4, "four tiles");
    let size_bytes = usize::try_from(picture.header().tile_info.tile_size_bytes).expect("a size");
    // The picture's bitstream is the frame OBU.
    let first_tile = usize::try_from(picture.tiles[0].offset).expect("an offset");
    TiledFrame {
        size_field: frame.start + first_tile - size_bytes,
        size_bytes,
        data,
    }
}

#[test]
fn a_tile_size_past_the_tile_group_is_an_error() {
    let mut frame = first_tiled_frame();
    for byte in &mut frame.data[frame.size_field..frame.size_field + frame.size_bytes] {
        *byte = 0xFF;
    }
    let error = Av1Stream::new().push(0, &frame.data).err();
    assert!(
        matches!(error, Some(DecodeError::InvalidStream(_))),
        "{error:?}"
    );
}

#[test]
fn a_tile_group_ending_before_it_starts_is_an_error() {
    let mut frame = first_tiled_frame();
    // tile_start_and_end_present_flag set, tg_start 3, tg_end 0.
    let group_header = frame.size_field - 1;
    assert_eq!(frame.data[group_header], 0, "a flag of 0, then alignment");
    frame.data[group_header] = 0b1110_0000;
    let error = Av1Stream::new().push(0, &frame.data).err();
    assert!(
        matches!(error, Some(DecodeError::InvalidStream(_))),
        "{error:?}"
    );
}

#[test]
fn a_frame_obu_shorter_than_the_frame_header_it_copies_is_an_error() {
    let mut frame = first_tiled_frame();
    // The tile group's header, a byte before the first tile size:
    // tile_start_and_end_present_flag set, tg_start and tg_end 0 (two
    // bits each for four tiles). The frame header stays current.
    let group_header = frame.size_field - 1;
    assert_eq!(frame.data[group_header], 0, "a flag of 0, then alignment");
    frame.data[group_header] = 0x80;
    let mut stream = Av1Stream::new();
    stream.push(0, &frame.data).expect("the first tile parses");
    // A frame OBU of one byte: the parser copies the current frame
    // header for it, which is longer.
    let error = stream.push(0, &[0x32, 0x01, 0x00]).err();
    assert!(
        matches!(error, Some(DecodeError::InvalidStream(_))),
        "{error:?}"
    );
}
