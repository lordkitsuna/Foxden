//! P16.8b: the AV1 fixture streams decoded on the GPU, every output frame
//! bit for bit equal to jellyfin-ffmpeg's decode (libdav1d's framemd5,
//! without film grain).

use std::collections::HashMap;

use foxden_gpu::Av1Decoder;
use foxden_gpu::DecodedFrame;
use foxden_gpu::VisibleRect;
use foxden_gpu::av1::Av1Picture;
use foxden_gpu::av1::Av1Stream;
use foxden_gpu::av1::DpbSlot;
use foxden_gpu::av1::StreamEvent;

use crate::common;

/// The whole decoded frame (the upscaled width by the frame height).
fn visible_rect(picture: &Av1Picture) -> VisibleRect {
    let header = picture.header();
    VisibleRect {
        left: 0,
        top: 0,
        width: header.upscaled_width,
        height: header.frame_height,
    }
}

/// Pushes `name` to the stream a temporal unit at a time, decodes every
/// frame on the GPU and checks every output frame; returns the last
/// frame read.
fn check_decode(name: &str) -> Option<DecodedFrame> {
    let device = common::video_device()?;
    let data = std::fs::read(common::fixture(name, "obu")).expect("fixture stream");
    let mut stream = Av1Stream::new();
    for unit in common::temporal_units(&data) {
        stream.push(0, unit).expect("the stream parses");
    }
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");

    let mut decoder: Option<Av1Decoder<'_>> = None;
    let mut visible: HashMap<DpbSlot, VisibleRect> = HashMap::new();
    let mut actual = Vec::new();
    let mut last = None;
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                let fits = decoder
                    .as_ref()
                    .is_some_and(|decoder| decoder.fits(&picture, slot_count));
                if !fits {
                    // The old decoder (if any) goes before the new one is made.
                    drop(decoder.take());
                    decoder =
                        Some(Av1Decoder::new(&device, &picture, slot_count).expect("a decoder"));
                }
                visible.insert(picture.slot, visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the frame decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a frame was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                let planar = frame.to_planar(visible[&slot]);
                actual.push(common::md5_hex(&planar));
                last = Some(frame);
            }
        }
    }
    let expected = common::frame_checksums(name);
    assert_eq!(actual.len(), expected.len(), "{name}: frame count");
    let differing: Vec<usize> = (0..expected.len())
        .filter(|index| actual[*index] != expected[*index])
        .collect();
    assert!(
        differing.is_empty(),
        "{name}: frames {differing:?} differ from ffmpeg's"
    );
    last
}

#[test]
fn main_decodes_bit_exact() {
    check_decode("av1_main");
}

#[test]
fn main10_decodes_bit_exact_to_p010() {
    let frame = check_decode("av1_main10");
    assert!(
        frame.is_none_or(|frame| matches!(frame, DecodedFrame::P010(_))),
        "10-bit frames read back as P010"
    );
}

#[test]
fn tiles_decode_bit_exact() {
    check_decode("av1_tiles");
}

#[test]
fn key_frames_decode_bit_exact() {
    check_decode("av1_keyframes");
}

#[test]
fn intra_only_frames_decode_bit_exact() {
    check_decode("av1_intra_only");
}

#[test]
fn overlays_decode_bit_exact() {
    check_decode("av1_overlay");
}

#[test]
fn film_grain_frames_decode_bit_exact_without_grain() {
    check_decode("av1_film_grain");
    check_decode("av1_heavy_grain");
}

#[test]
fn loop_restoration_decodes_bit_exact() {
    check_decode("av1_restoration");
}
