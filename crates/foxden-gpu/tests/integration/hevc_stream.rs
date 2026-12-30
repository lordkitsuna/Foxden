//! The HEVC stream state against jellyfin-ffmpeg's view of the fixture
//! streams (scripts/gen-video-fixtures.sh): every picture is decoded and
//! output once, in presentation order, from a slot nothing overwrote,
//! with every reference it uses still in its slot.

use cros_codecs::codec::h265::parser::Nalu;
use cros_codecs::codec::h265::parser::NaluType;
use cros_codecs::codec::h265::parser::Parser;
use foxden_gpu::DecodeError;
use foxden_gpu::hevc::DpbSlot;
use foxden_gpu::hevc::HevcPicture;
use foxden_gpu::hevc::HevcStream;
use foxden_gpu::hevc::PictureId;
use foxden_gpu::hevc::StreamEvent;
use std::collections::HashMap;
use std::io::Cursor;

use crate::common;

/// What feeding a whole fixture through the stream state produced.
struct Run {
    decoded: Vec<HevcPicture>,
    /// Output pictures, in output order.
    output: Vec<PictureId>,
    slot_count: usize,
}

/// Checks `picture`'s references against what the slots hold:
/// `orders` maps each slot to the order count of the picture in it.
fn check_references(picture: &HevcPicture, orders: &HashMap<DpbSlot, i32>) {
    for reference in &picture.references {
        assert_ne!(
            reference.slot, picture.slot,
            "{:?} overwrites a reference",
            picture.id
        );
        assert_eq!(
            orders.get(&reference.slot),
            Some(&reference.order),
            "{:?}: reference {} is not in its slot",
            picture.id,
            reference.order
        );
    }
    let used = picture
        .st_curr_before
        .iter()
        .chain(&picture.st_curr_after)
        .chain(&picture.lt_curr);
    for slot in used {
        assert!(
            picture
                .references
                .iter()
                .any(|reference| reference.slot == *slot),
            "{:?} uses slot {slot:?}, which is not a reference",
            picture.id
        );
    }
    if picture.is_irap {
        assert!(
            picture.st_curr_before.is_empty() && picture.st_curr_after.is_empty(),
            "an IRAP picture predicts from nothing"
        );
    }
}

/// Feeds the whole stream and follows the events as a decoder would,
/// checking that no output slot was overwritten before it was output.
fn run(name: &str) -> Result<Run, DecodeError> {
    let data = std::fs::read(common::fixture(name, "hevc")).expect("fixture stream");
    let mut stream = HevcStream::new();
    stream.push(0, &data)?;
    stream.finish()?;
    let slot_count = stream.slot_count().expect("a sequence started");

    let mut decoded = Vec::new();
    let mut output = Vec::new();
    let mut slots: HashMap<DpbSlot, PictureId> = HashMap::new();
    let mut orders: HashMap<DpbSlot, i32> = HashMap::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                assert!(
                    usize::from(picture.slot.0) < slot_count,
                    "slot out of range"
                );
                check_references(&picture, &orders);
                slots.insert(picture.slot, picture.id);
                orders.insert(picture.slot, picture.order);
                decoded.push(*picture);
            }
            StreamEvent::Output { picture, slot, .. } => {
                assert_eq!(
                    slots.get(&slot),
                    Some(&picture),
                    "slot {slot:?} was overwritten"
                );
                output.push(picture);
            }
        }
    }
    Ok(Run {
        decoded,
        output,
        slot_count,
    })
}

/// The output order ffmpeg sees: decode indexes sorted by pts.
fn expected_output(name: &str) -> Vec<PictureId> {
    let text = std::fs::read_to_string(common::fixture(name, "pts.txt")).expect("fixture pts");
    let mut pts: Vec<(i64, u64)> = Vec::new();
    for (index, line) in (0_u64..).zip(text.lines()) {
        let value: i64 = line.trim().parse().expect("a pts");
        pts.push((value, index));
    }
    pts.sort_unstable();
    pts.into_iter().map(|(_, index)| PictureId(index)).collect()
}

fn check_order(name: &str) -> Run {
    let run = run(name).expect("the stream decodes");
    assert_eq!(run.decoded.len(), 24, "{name}: pictures decoded");
    assert_eq!(run.output, expected_output(name), "{name}: output order");
    run
}

#[test]
fn b_pyramid_reorders_from_idr_pictures() {
    let run = check_order("hevc_main_bframes");
    assert!(run.decoded[0].is_idr, "the first picture is an IDR picture");
    assert!(run.decoded[12].is_idr, "keyint 12 starts a new IDR picture");
    let most = run
        .decoded
        .iter()
        .map(|picture| picture.references.len())
        .max()
        .unwrap_or(0);
    assert!(most >= 3, "references kept: {most}");
    let both_sides = run
        .decoded
        .iter()
        .any(|picture| !picture.st_curr_before.is_empty() && !picture.st_curr_after.is_empty());
    assert!(both_sides, "B pictures predict from both sides");
    assert!(run.slot_count > most, "slots: {}", run.slot_count);
}

#[test]
fn open_gop_orders_leading_pictures() {
    let run = check_order("hevc_open_gop");
    let cra_count = run
        .decoded
        .iter()
        .filter(|picture| picture.is_irap && !picture.is_idr)
        .count();
    assert!(cra_count >= 2, "CRA pictures after the first: {cra_count}");
}

#[test]
fn main10_orders() {
    let run = check_order("hevc_main10");
    assert_eq!(run.decoded[0].sps().bit_depth_luma_minus8, 2);
}

#[test]
fn slice_segments_of_a_picture_are_gathered() {
    let run = check_order("hevc_slices_cropped");
    for picture in &run.decoded {
        assert_eq!(picture.slice_offsets.len(), 3, "{:?}", picture.id);
        for &offset in &picture.slice_offsets {
            let start = usize::try_from(offset).expect("offset");
            assert_eq!(picture.bitstream[start..start + 3], [0, 0, 1]);
        }
    }
    let sps = run.decoded[0].sps();
    let visible = sps.visible_rectangle();
    assert_eq!(
        (visible.max.x - visible.min.x, visible.max.y - visible.min.y),
        (200, 140)
    );
}

#[test]
fn prefix_sei_between_slice_segments_keeps_the_picture() {
    // A prefix SEI (a user data message) before every slice segment but
    // a picture's first, as decoding unit information SEI come
    // (7.4.2.4.4 allows them anywhere before the last one).
    const SEI: [u8; 8] = [0, 0, 1, 39 << 1, 1, 5, 0, 0x80];
    let data =
        std::fs::read(common::fixture("hevc_slices_cropped", "hevc")).expect("fixture stream");
    let mut with_sei = Vec::with_capacity(data.len() * 2);
    let mut copied = 0;
    for unit in common::nal_units(&data) {
        let first_in_picture = data[unit.start + 2] & 0x80 != 0;
        if unit.kind < 32 && !first_in_picture {
            let start_code = unit.start - 3;
            with_sei.extend_from_slice(&data[copied..start_code]);
            with_sei.extend_from_slice(&SEI);
            copied = start_code;
        }
    }
    with_sei.extend_from_slice(&data[copied..]);
    assert!(with_sei.len() > data.len(), "SEI were inserted");

    let mut stream = HevcStream::new();
    stream.push(0, &with_sei).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let mut decoded = 0;
    while let Some(event) = stream.next_event() {
        if let StreamEvent::Decode(picture) = event {
            assert_eq!(picture.slice_offsets.len(), 3, "{:?}", picture.id);
            decoded += 1;
        }
    }
    assert_eq!(decoded, 24, "pictures decoded");
}

#[test]
fn wavefront_slices_with_many_entry_points_parse() {
    // 36 CTU rows: 35 entry points in each slice header (ADR 0075).
    let run = check_order("hevc_wavefronts");
    assert!(run.decoded[0].pps().entropy_coding_sync_enabled_flag);
}

#[test]
fn chroma_422_is_declined() {
    let error = run("hevc_422").err();
    assert_eq!(
        error,
        Some(DecodeError::Unsupported("chroma other than 4:2:0"))
    );
}

#[test]
fn decoding_from_a_later_cra_skips_its_leading_pictures() {
    /// `nal_unit_type` of RASL pictures.
    const RASL: [u8; 2] = [8, 9];
    let data = std::fs::read(common::fixture("hevc_open_gop", "hevc")).expect("fixture stream");
    let cut = common::cut_at_second_cra(&data);
    let pictures: Vec<u8> = common::nal_units(&cut)
        .into_iter()
        .map(|unit| unit.kind)
        .filter(|kind| *kind < 32)
        .collect();
    let leading = pictures
        .iter()
        .skip(1)
        .take_while(|kind| RASL.contains(kind))
        .count();
    assert!(leading > 0, "the CRA picture has leading pictures");

    let mut stream = HevcStream::new();
    stream.push(0, &cut).expect("the cut stream parses");
    stream.finish().expect("the cut stream ends");
    let mut decoded = 0;
    let mut output = 0;
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                if decoded == 0 {
                    assert!(picture.is_irap && !picture.is_idr, "starts at the CRA");
                }
                decoded += 1;
            }
            StreamEvent::Output { .. } => output += 1,
        }
    }
    assert_eq!(
        decoded,
        pictures.len() - leading,
        "all but the leading pictures"
    );
    assert_eq!(output, decoded);
}

#[test]
fn nal_units_shorter_than_their_header_are_errors() {
    // A second header byte of zero counts as a trailing zero: the NAL
    // unit is one byte long.
    for (kind, header) in [("VPS", 0x40), ("SPS", 0x42), ("TRAIL_R", 0x02)] {
        let error = HevcStream::new().push(0, &[0, 0, 1, header, 0]).err();
        assert!(
            matches!(error, Some(DecodeError::InvalidStream(_))),
            "{kind}: {error:?}"
        );
    }
    // A PPS that does not parse waits for its SPS.
    HevcStream::new()
        .push(0, &[0, 0, 1, 0x44, 0])
        .expect("the PPS waits");
}

#[test]
fn more_than_seven_sub_layers_are_errors() {
    // profile_tier_level(): 88 bits of general profile, level 3.1, then
    // the sub-layer flags.
    let mut profile = vec![0xFF; 11];
    profile.extend_from_slice(&[93, 0xFF, 0xFF, 0xFF]);
    // vps_max_sub_layers_minus1 7 (the last three bits of 0x0F), then
    // vps_reserved_0xffff_16bits.
    let mut vps = vec![0, 0, 1, 0x40, 0x01, 0x0C, 0x0F, 0xFF, 0xFF];
    vps.extend_from_slice(&profile);
    // sps_max_sub_layers_minus1 7.
    let mut sps = vec![0, 0, 1, 0x42, 0x01, 0x0F];
    sps.extend_from_slice(&profile);
    for (kind, unit) in [("VPS", vps), ("SPS", sps)] {
        let error = HevcStream::new().push(0, &unit).err();
        assert!(
            matches!(error, Some(DecodeError::InvalidStream(_))),
            "{kind}: {error:?}"
        );
    }
}

/// A parser that has read hevc_main_bframes' VPS and SPS (8 bit, SPS 0).
fn parser_with_an_sps() -> Parser {
    let data = std::fs::read(common::fixture("hevc_main_bframes", "hevc")).expect("fixture stream");
    let mut parser = Parser::default();
    let mut cursor = Cursor::new(data.as_slice());
    while let Ok(nalu) = Nalu::next(&mut cursor) {
        match nalu.header.type_ {
            NaluType::VpsNut => {
                parser.parse_vps(&nalu).expect("the VPS parses");
            }
            NaluType::SpsNut => {
                parser.parse_sps(&nalu).expect("the SPS parses");
                break;
            }
            _ => {}
        }
    }
    let sps = parser.get_sps(0).expect("SPS 0");
    assert_eq!(sps.bit_depth_luma_minus8, 0, "8 bit luma");
    assert_eq!(sps.bit_depth_chroma_minus8, 0, "8 bit chroma");
    parser
}

/// A PPS NAL unit with the fields in `bits` (spaces ignored), then
/// rbsp_trailing_bits().
fn pps_unit(bits: &str) -> Vec<u8> {
    let mut bits = bits.replace(' ', "");
    bits.push('1');
    while !bits.len().is_multiple_of(8) {
        bits.push('0');
    }
    let mut unit = vec![0, 0, 1, 0x44, 0x01];
    for chunk in bits.as_bytes().chunks(8) {
        let text = std::str::from_utf8(chunk).expect("ASCII digits");
        unit.push(u8::from_str_radix(text, 2).expect("binary digits"));
    }
    unit
}

/// The PPS fields up to `pps_scaling_list_data_present_flag`: PPS 0 of
/// SPS 0, every flag off and every value 0.
const PPS_START: &str = "1 1 0 0 000 0 0 1 1 1 0 0 0 1 1 0 0 0 0 0 0 0 0";

#[test]
fn an_8_bit_pps_range_extension_parses() {
    let mut parser = parser_with_an_sps();
    // No scaling lists or list modification, log2_parallel_merge_level 2;
    // pps_extension_present_flag, then the range extension's flag and
    // the other three and pps_extension_4bits; then the range extension:
    // no cross-component prediction or chroma QP offset lists, both
    // log2_sao_offset_scale 0 (at most Max(0, 8 - 10)).
    let unit = pps_unit(&format!("{PPS_START} 0 0 1 0 1 1000 0000 0 0 1 1"));
    let mut cursor = Cursor::new(unit.as_slice());
    let nalu = Nalu::next(&mut cursor).expect("a NAL unit");
    let pps = parser.parse_pps(&nalu).expect("the PPS parses");
    assert!(pps.range_extension_flag, "a range extension");
    assert_eq!(pps.range_extension.log2_sao_offset_scale_luma, 0, "luma");
    assert_eq!(
        pps.range_extension.log2_sao_offset_scale_chroma, 0,
        "chroma"
    );
}

#[test]
fn a_scaling_list_predicted_from_before_the_first_is_an_error() {
    let mut parser = parser_with_an_sps();
    // pps_scaling_list_data_present_flag; the first 4x4 list predicted
    // (scaling_list_pred_mode_flag 0) from one before it
    // (scaling_list_pred_matrix_id_delta 1, where only 0 is allowed).
    let unit = pps_unit(&format!("{PPS_START} 1 0 010"));
    let mut cursor = Cursor::new(unit.as_slice());
    let nalu = Nalu::next(&mut cursor).expect("a NAL unit");
    let error = parser.parse_pps(&nalu).err();
    assert!(error.is_some(), "the delta is out of range");
}
