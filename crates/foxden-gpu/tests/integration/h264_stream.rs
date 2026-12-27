//! The H.264 stream state against jellyfin-ffmpeg's view of the fixture
//! streams (scripts/gen-video-fixtures.sh): every picture is decoded and
//! output once, in presentation order, from a slot nothing overwrote.

use foxden_gpu::DecodeError;
use foxden_gpu::h264::DpbSlot;
use foxden_gpu::h264::H264Picture;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::PictureId;
use foxden_gpu::h264::StreamEvent;
use std::collections::HashMap;

use crate::common::fixture;

/// What feeding a whole fixture through the stream state produced.
struct Run {
    decoded: Vec<H264Picture>,
    /// Output pictures, in output order.
    output: Vec<PictureId>,
    slot_count: usize,
}

/// Feeds the whole stream and follows the events as a decoder would,
/// checking that no output slot was overwritten before it was output.
fn run(name: &str) -> Result<Run, DecodeError> {
    let data = std::fs::read(fixture(name, "h264")).expect("fixture stream");
    let mut stream = H264Stream::new();
    stream.push(0, &data)?;
    stream.finish()?;
    let slot_count = stream.slot_count().expect("a sequence started");

    let mut decoded = Vec::new();
    let mut output = Vec::new();
    let mut slots: HashMap<DpbSlot, PictureId> = HashMap::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                assert!(
                    usize::from(picture.slot.0) < slot_count,
                    "slot out of range"
                );
                for reference in &picture.references {
                    assert_ne!(
                        reference.slot, picture.slot,
                        "{:?} overwrites a reference",
                        picture.id
                    );
                    assert!(
                        slots.contains_key(&reference.slot),
                        "reference to an empty slot"
                    );
                }
                slots.insert(picture.slot, picture.id);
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
    let text = std::fs::read_to_string(fixture(name, "pts.txt")).expect("fixture pts");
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
fn baseline_outputs_in_decode_order() {
    let run = check_order("h264_baseline");
    let first = &run.decoded[0];
    assert!(
        first.is_intra && first.idr_pic_id.is_some(),
        "first picture: {first:?}"
    );
    assert!(
        run.decoded[12].idr_pic_id.is_some(),
        "keyint 12 starts a new IDR"
    );
    let non_reference = run.decoded.iter().find(|picture| !picture.is_reference);
    assert!(
        non_reference.is_none(),
        "Baseline here has only references: {non_reference:?}"
    );
}

#[test]
fn b_pyramid_reorders_and_keeps_four_references() {
    let run = check_order("h264_high_bframes");
    let most = run
        .decoded
        .iter()
        .map(|picture| picture.references.len())
        .max();
    assert_eq!(most, Some(4));
    let non_references = run
        .decoded
        .iter()
        .filter(|picture| !picture.is_reference)
        .count();
    assert!(
        non_references > 0,
        "B-frames that are not references: {non_references}"
    );
    assert!(
        run.slot_count > 4,
        "slots for four references and more: {}",
        run.slot_count
    );
}

#[test]
fn pictures_keep_their_own_sequences_slot_count() {
    // h264_high_bframes keeps four frames in its DPB, h264_baseline three:
    // the one followed by the other changes sequence, as a segment of a
    // file whose encoder settings change does.
    let mut data = std::fs::read(fixture("h264_high_bframes", "h264")).expect("fixture stream");
    data.extend(std::fs::read(fixture("h264_baseline", "h264")).expect("fixture stream"));
    let mut stream = H264Stream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let last = stream.slot_count().expect("a sequence started");
    let mut decoded = Vec::new();
    while let Some(event) = stream.next_event() {
        if let StreamEvent::Decode(picture) = event {
            decoded.push(picture);
        }
    }
    assert_eq!(decoded.len(), 48, "pictures decoded");
    assert_eq!(last, 4, "the stream ends with the baseline sequence");
    for picture in &decoded {
        assert!(
            usize::from(picture.slot.0) < picture.slot_count,
            "{:?} is outside its sequence's slots",
            picture.id
        );
    }
    let (first, second) = decoded.split_at(24);
    assert!(first.iter().all(|picture| picture.slot_count == 5));
    assert!(second.iter().all(|picture| picture.slot_count == last));
    // Four references and the picture decoded beside them take five
    // slots: a decoder sized by the stream's last count could not hold
    // the first sequence.
    assert!(
        first
            .iter()
            .any(|picture| usize::from(picture.slot.0) >= last),
        "the first sequence uses a slot the second has not"
    );
}

#[test]
fn slices_of_a_picture_are_gathered() {
    let run = check_order("h264_slices");
    for picture in &run.decoded {
        assert_eq!(picture.slice_offsets.len(), 4, "{:?}", picture.id);
        for &offset in &picture.slice_offsets {
            let start = usize::try_from(offset).expect("offset");
            assert_eq!(picture.bitstream[start..start + 3], [0, 0, 1]);
        }
    }
}

#[test]
fn cavlc_weighted_prediction_stream_orders() {
    check_order("h264_high_cavlc");
}

#[test]
fn cropped_stream_orders() {
    let run = check_order("h264_cropped");
    let sps = run.decoded[0].sps();
    assert_eq!((sps.width(), sps.height()), (112, 64));
    let visible = sps.visible_rectangle();
    assert_eq!(
        (visible.max.x - visible.min.x, visible.max.y - visible.min.y),
        (100, 60)
    );
}

#[test]
fn open_gop_orders_across_recovery_points() {
    let run = check_order("h264_open_gop");
    let idr_count = run
        .decoded
        .iter()
        .filter(|picture| picture.idr_pic_id.is_some())
        .count();
    assert_eq!(idr_count, 1, "only the first picture is an IDR picture");
}

#[test]
fn interlaced_stream_is_declined() {
    let error = run("h264_interlaced").err();
    assert_eq!(error, Some(DecodeError::Unsupported("interlaced coding")));
}

#[test]
fn scaling_list_stream_carries_its_lists() {
    let run = check_order("h264_scaling_lists");
    let picture = &run.decoded[0];
    let present = picture.sps().seq_scaling_matrix_present_flag
        || picture.pps().pic_scaling_matrix_present_flag;
    assert!(present, "cqm=jvt writes scaling lists");
}
