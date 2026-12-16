//! P16.3b: the fixture streams decoded on the GPU, every output frame
//! bit for bit equal to jellyfin-ffmpeg's decode (its framemd5).

use foxden_gpu::H264Decoder;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::StreamEvent;

use crate::common;

/// Decodes `name` on the GPU and checks every output frame.
fn check_decode(name: &str) {
    let data = std::fs::read(common::fixture(name, "h264")).expect("fixture stream");
    check_stream(name, &data);
}

/// Decodes `data`, a form of `name`, on the GPU and checks every output
/// frame against `name`'s.
fn check_stream(name: &str, data: &[u8]) {
    let Some(device) = common::video_device() else {
        return;
    };
    let mut stream = H264Stream::new();
    stream.push(0, data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");

    let expected = common::frame_checksums(name);
    let mut decoder: Option<H264Decoder<'_>> = None;
    let mut visible = None;
    let mut actual = Vec::new();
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
                        Some(H264Decoder::new(&device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(common::visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                let planar = frame.to_planar(visible.expect("a picture was decoded first"));
                actual.push(common::md5_hex(&planar));
            }
        }
    }
    assert_eq!(actual.len(), expected.len(), "{name}: frame count");
    for index in 0..actual.len() {
        let (actual, expected) = (&actual[index], &expected[index]);
        assert_eq!(
            actual, expected,
            "{name}: frame {index} differs from ffmpeg's"
        );
    }
}

#[test]
fn reserved_and_unspecified_units_are_skipped() {
    /// A NAL unit of the unspecified type 30.
    const UNSPECIFIED: [u8; 6] = [0, 0, 1, 30, 0x19, 0x80];
    let name = "h264_high_bframes";
    let data = std::fs::read(common::fixture(name, "h264")).expect("fixture stream");
    let units = common::nal_units(&data);
    let mut with_units = Vec::with_capacity(data.len() + units.len() * UNSPECIFIED.len());
    for (index, unit) in units.iter().enumerate() {
        let start = if index == 0 { 0 } else { unit.start - 3 };
        let end = units
            .get(index + 1)
            .map_or(data.len(), |next| next.start - 3);
        with_units.extend_from_slice(&data[start..end]);
        // H.264's `nal_unit_type`: 1 and 5 are slices.
        if matches!(data[unit.start] & 0x1F, 1 | 5) {
            with_units.extend_from_slice(&UNSPECIFIED);
        }
    }
    check_stream(name, &with_units);
}

#[test]
fn baseline_decodes_bit_exact() {
    check_decode("h264_baseline");
}

#[test]
fn b_pyramid_decodes_bit_exact() {
    check_decode("h264_high_bframes");
}

#[test]
fn slices_decode_bit_exact() {
    check_decode("h264_slices");
}

#[test]
fn cavlc_weighted_prediction_decodes_bit_exact() {
    check_decode("h264_high_cavlc");
}

#[test]
fn cropped_stream_decodes_bit_exact() {
    check_decode("h264_cropped");
}

#[test]
fn open_gop_decodes_bit_exact() {
    check_decode("h264_open_gop");
}

#[test]
fn scaling_lists_decode_bit_exact() {
    check_decode("h264_scaling_lists");
}
