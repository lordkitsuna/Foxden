//! P16.8c: the VP9 fixture streams decoded on the GPU, every output frame
//! bit for bit equal to jellyfin-ffmpeg's decode (its framemd5).

use std::collections::HashMap;

use foxden_gpu::DecodedFrame;
use foxden_gpu::GpuError;
use foxden_gpu::VisibleRect;
use foxden_gpu::Vp9Decoder;
use foxden_gpu::vp9::DpbSlot;
use foxden_gpu::vp9::FrameHeader;
use foxden_gpu::vp9::FrameKind;
use foxden_gpu::vp9::StreamEvent;
use foxden_gpu::vp9::Vp9Stream;

use crate::common;

/// The whole decoded frame.
fn visible_rect(header: &FrameHeader) -> VisibleRect {
    VisibleRect {
        left: 0,
        top: 0,
        width: header.width,
        height: header.height,
    }
}

/// Pushes `name`'s packets to the stream, decodes every frame on the GPU
/// and checks every output frame; returns the last frame read.
fn check_decode(name: &str) -> Option<DecodedFrame> {
    let device = common::video_device()?;
    let mut stream = Vp9Stream::new();
    for packet in common::ivf_packets(name) {
        stream
            .push(packet.timestamp, &packet.data)
            .expect("the stream parses");
    }
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a key frame");

    let mut decoder: Option<Vp9Decoder<'_>> = None;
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
                    match Vp9Decoder::new(&device, &picture, slot_count) {
                        Ok(made) => decoder = Some(made),
                        Err(GpuError::NotSupported(reason)) => {
                            // A profile the device or its driver does not
                            // decode (right).
                            eprintln!("{name} skipped: {reason}");
                            return None;
                        }
                        Err(error) => panic!("{name}: no decoder: {error}"),
                    }
                }
                visible.insert(picture.slot, visible_rect(&picture.header));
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
fn alt_ref_frames_decode_bit_exact() {
    check_decode("vp9_altref");
}

#[test]
fn profile2_decodes_bit_exact_to_p010() {
    let frame = check_decode("vp9_profile2");
    assert!(
        frame.is_none_or(|frame| matches!(frame, DecodedFrame::P010(_))),
        "10-bit frames read back as P010"
    );
}

#[test]
fn backward_adaptation_decodes_bit_exact() {
    check_decode("vp9_backward_adaptation");
}

#[test]
fn odd_sizes_decode_bit_exact() {
    check_decode("vp9_odd_size");
}

#[test]
fn tiles_decode_bit_exact() {
    check_decode("vp9_tiles");
}

#[test]
fn error_resilient_frames_decode_bit_exact() {
    check_decode("vp9_error_resilient");
}

#[test]
fn segmentation_decodes_bit_exact() {
    check_decode("vp9_segmentation");
}

#[test]
fn cyclic_refresh_decodes_bit_exact() {
    check_decode("vp9_cyclic_refresh");
}

#[test]
fn a_new_size_at_a_key_frame_decodes_bit_exact() {
    check_decode("vp9_resize");
}

#[test]
fn a_decoder_starts_at_a_key_frame() {
    let Some(device) = common::video_device() else {
        return;
    };
    let mut stream = Vp9Stream::new();
    for packet in common::ivf_packets("vp9_altref").iter().take(3) {
        stream
            .push(packet.timestamp, &packet.data)
            .expect("the stream parses");
    }
    let mut inter = None;
    while let Some(event) = stream.next_event() {
        if let StreamEvent::Decode(picture) = event
            && picture.header.kind == FrameKind::Inter
        {
            inter = Some(picture);
        }
    }
    let inter = inter.expect("an inter frame");
    assert!(
        matches!(
            Vp9Decoder::new(&device, &inter, 9),
            Err(GpuError::NotSupported(_))
        ),
        "no decoder from an inter frame"
    );
}
