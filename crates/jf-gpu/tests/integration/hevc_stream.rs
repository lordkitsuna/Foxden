//! The HEVC stream state against jellyfin-ffmpeg's view of the fixture
//! streams (scripts/gen-video-fixtures.sh): every picture is decoded and
//! output once, in presentation order, from a slot nothing overwrote,
//! with every reference it uses still in its slot.

use jf_gpu::DecodeError;
use jf_gpu::hevc::DpbSlot;
use jf_gpu::hevc::HevcPicture;
use jf_gpu::hevc::HevcStream;
use jf_gpu::hevc::PictureId;
use jf_gpu::hevc::StreamEvent;
use std::collections::HashMap;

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
                decoded.push(picture);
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
fn chroma_422_is_declined() {
    let error = run("hevc_422").err();
    assert_eq!(
        error,
        Some(DecodeError::Unsupported("chroma other than 4:2:0"))
    );
}

/// A NAL unit of an Annex B stream.
#[derive(Debug, Clone, Copy)]
struct NalUnit {
    /// Where it starts, after its start code.
    start: usize,
    /// `nal_unit_type`.
    kind: u8,
}

/// Each NAL unit of `data`.
fn nal_units(data: &[u8]) -> Vec<NalUnit> {
    let mut units = Vec::new();
    let mut index = 0;
    while index + 4 <= data.len() {
        if data[index..index + 3] == [0, 0, 1] {
            units.push(NalUnit {
                start: index + 3,
                kind: (data[index + 3] >> 1) & 0x3F,
            });
            index += 3;
        } else {
            index += 1;
        }
    }
    units
}

#[test]
fn decoding_from_a_later_cra_skips_its_leading_pictures() {
    /// `nal_unit_type` of a CRA picture and of RASL pictures.
    const CRA: u8 = 21;
    const RASL: [u8; 2] = [8, 9];
    let data = std::fs::read(common::fixture("hevc_open_gop", "hevc")).expect("fixture stream");
    let units = nal_units(&data);
    let first_slice = units
        .iter()
        .find(|unit| unit.kind < 32)
        .expect("a slice")
        .start;
    let cra = units
        .iter()
        .filter(|unit| unit.kind == CRA)
        .nth(1)
        .expect("a CRA picture after the first")
        .start;
    // The parameter sets, then the stream from the CRA picture (each
    // picture is one slice segment here).
    let mut cut = data[..first_slice - 3].to_vec();
    cut.extend_from_slice(&data[cra - 3..]);
    let pictures: Vec<u8> = nal_units(&cut)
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
