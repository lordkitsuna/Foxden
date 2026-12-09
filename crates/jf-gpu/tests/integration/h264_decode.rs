//! P16.3b: the fixture streams decoded on the GPU, every output frame
//! bit for bit equal to jellyfin-ffmpeg's decode (its framemd5).

use jf_gpu::H264Decoder;
use jf_gpu::VisibleRect;
use jf_gpu::h264::H264Stream;
use jf_gpu::h264::StreamEvent;
use md5::Digest;
use md5::Md5;

use crate::common;

/// The MD5s of ffmpeg's output frames, in output order.
fn expected_checksums(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(common::fixture(name, "framemd5")).expect("fixture md5");
    let mut checksums = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let checksum = line.rsplit(',').next().expect("a checksum column");
        checksums.push(checksum.trim().to_owned());
    }
    checksums
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Decodes `name` on the GPU and checks every output frame.
fn check_decode(name: &str) {
    let Some(device) = common::video_device() else {
        return;
    };
    let data = std::fs::read(common::fixture(name, "h264")).expect("fixture stream");
    let mut stream = H264Stream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");

    let expected = expected_checksums(name);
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
                let rectangle = picture.sps().visible_rectangle();
                visible = Some(VisibleRect {
                    left: rectangle.min.x,
                    top: rectangle.min.y,
                    width: rectangle.max.x - rectangle.min.x,
                    height: rectangle.max.y - rectangle.min.y,
                });
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                let planar = frame.to_planar(visible.expect("a picture was decoded first"));
                actual.push(hex(&Md5::digest(&planar)));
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
