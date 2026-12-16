//! The VP9 stream state against jellyfin-ffmpeg's view of the fixture
//! streams (scripts/gen-video-fixtures.sh): one frame output per packet,
//! in order, from a slot nothing overwrote, with every reference a frame
//! uses still in its slot.

use std::collections::HashMap;

use foxden_gpu::DecodeError;
use foxden_gpu::vp9::DpbSlot;
use foxden_gpu::vp9::FrameKind;
use foxden_gpu::vp9::PictureId;
use foxden_gpu::vp9::StreamEvent;
use foxden_gpu::vp9::Vp9Picture;
use foxden_gpu::vp9::Vp9Stream;

use crate::common;

/// What feeding a fixture's packets through the stream state produced.
struct Run {
    decoded: Vec<Vp9Picture>,
    /// The timestamps of the output frames, in output order.
    output: Vec<u64>,
    /// How many packets were frames shown again.
    shown_again: usize,
}

/// Feeds `packets` and follows the events as a decoder would, checking
/// slots and references.
fn run_packets(packets: &[common::IvfPacket]) -> Result<Run, DecodeError> {
    let mut stream = Vp9Stream::new();
    for packet in packets {
        stream.push(packet.timestamp, &packet.data)?;
    }
    stream.finish()?;
    assert_eq!(stream.slot_count(), Some(9), "eight references and one");

    let mut decoded: Vec<Vp9Picture> = Vec::new();
    let mut output = Vec::new();
    let mut shown_again = 0;
    let mut slots: HashMap<DpbSlot, PictureId> = HashMap::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                assert!(picture.slot.0 < 9, "slot {:?} out of range", picture.slot);
                for reference in &picture.references {
                    assert_ne!(
                        *reference, picture.slot,
                        "{:?} overwrites a reference",
                        picture.id
                    );
                    assert!(
                        slots.contains_key(reference),
                        "{:?}: reference slot {reference:?} is empty",
                        picture.id
                    );
                }
                let header = &picture.header;
                let data_length = header.uncompressed_header_size + header.compressed_header_size;
                assert!(
                    usize::try_from(data_length).expect("a length") < picture.bitstream.len(),
                    "{:?}: headers of {data_length} bytes in {}",
                    picture.id,
                    picture.bitstream.len()
                );
                slots.insert(picture.slot, picture.id);
                decoded.push(*picture);
            }
            StreamEvent::Output {
                picture,
                slot,
                timestamp,
            } => {
                assert_eq!(
                    slots.get(&slot),
                    Some(&picture),
                    "slot {slot:?} was overwritten"
                );
                let last_decoded = decoded.last().map(|last| last.id);
                if last_decoded != Some(picture) {
                    shown_again += 1;
                }
                output.push(timestamp);
            }
        }
    }
    Ok(Run {
        decoded,
        output,
        shown_again,
    })
}

/// Feeds the fixture and checks the output order: one frame per packet,
/// with its timestamp.
fn check_order(name: &str) -> Run {
    let packets = common::ivf_packets(name);
    let timestamps: Vec<u64> = packets.iter().map(|packet| packet.timestamp).collect();
    let expected: Vec<u64> = common::packet_timestamps(name)
        .into_iter()
        .map(|pts| u64::try_from(pts).expect("a positive pts"))
        .collect();
    assert_eq!(timestamps, expected, "{name}: the IVF's timestamps");
    let run = run_packets(&packets).expect("the stream decodes");
    assert_eq!(run.output, timestamps, "{name}: output order");
    run
}

#[test]
fn alt_ref_frames_are_hidden_and_shown_later() {
    let run = check_order("vp9_altref");
    assert_eq!(
        run.decoded[0].header.kind,
        FrameKind::Key,
        "a key frame first"
    );
    let hidden = run
        .decoded
        .iter()
        .filter(|picture| !picture.header.show_frame)
        .count();
    assert!(hidden >= 4, "hidden frames: {hidden}");
    assert!(
        run.shown_again >= 4,
        "frames shown again: {}",
        run.shown_again
    );
    let with_previous = run
        .decoded
        .iter()
        .filter(|picture| picture.use_previous_motion_vectors)
        .count();
    assert!(
        with_previous > 0,
        "frames using the previous motion vectors"
    );
    assert!(
        run.decoded
            .iter()
            .any(|picture| picture.references.len() == 3),
        "frames with three references"
    );
}

#[test]
fn profile2_is_10_bit() {
    let run = check_order("vp9_profile2");
    let header = &run.decoded[0].header;
    assert_eq!(
        (header.profile, header.colour.bit_depth),
        (2, 10),
        "profile 2, 10 bits"
    );
}

#[test]
fn the_other_fixtures_order() {
    for name in ["vp9_odd_size", "vp9_error_resilient", "vp9_cyclic_refresh"] {
        check_order(name);
    }
    let run = check_order("vp9_backward_adaptation");
    assert!(
        run.decoded
            .iter()
            .any(|picture| !picture.header.frame_parallel_decoding_mode),
        "backward adaptation"
    );
}

#[test]
fn tile_columns_are_read() {
    let run = check_order("vp9_tiles");
    assert!(
        run.decoded
            .iter()
            .all(|picture| picture.header.tile_cols_log2 == 1),
        "two tile columns"
    );
}

#[test]
fn segmentation_is_read() {
    let run = check_order("vp9_segmentation");
    let header = &run.decoded[1].header;
    assert!(header.segmentation.enabled, "segmentation on");
    assert!(
        run.decoded
            .iter()
            .any(|picture| picture.header.segmentation.temporal_update),
        "a temporally predicted map"
    );
    assert!(
        run.decoded
            .iter()
            .any(|picture| picture.header.segmentation.feature_enabled[1][0]),
        "a quantizer feature"
    );
}

#[test]
fn a_new_size_comes_with_a_key_frame() {
    let run = check_order("vp9_resize");
    let key_frames: Vec<(u32, u32)> = run
        .decoded
        .iter()
        .filter(|picture| picture.header.kind == FrameKind::Key)
        .map(|picture| (picture.header.width, picture.header.height))
        .collect();
    assert_eq!(key_frames, [(96, 64), (128, 96)], "two key frames");
}

#[test]
fn bad_packets_are_errors() {
    let mut stream = Vp9Stream::new();
    assert!(stream.push(0, &[]).is_err(), "an empty packet");
    assert!(stream.push(0, &[0x00, 0x00]).is_err(), "no frame marker");
    let mut packets = common::ivf_packets("vp9_altref");
    packets[0].data.truncate(8);
    assert!(
        matches!(
            Vp9Stream::new().push(0, &packets[0].data),
            Err(DecodeError::InvalidStream(_))
        ),
        "a truncated header"
    );
}

#[test]
fn decoding_from_mid_stream_starts_at_the_next_key_frame() {
    let packets = common::ivf_packets("vp9_resize");
    let run = run_packets(&packets[1..]).expect("the cut stream decodes");
    assert_eq!(
        run.decoded[0].header.kind,
        FrameKind::Key,
        "starts at the key frame"
    );
    let timestamps: Vec<u64> = packets[12..]
        .iter()
        .map(|packet| packet.timestamp)
        .collect();
    assert_eq!(run.output, timestamps, "the frames from the key frame on");
}
