//! P16.6b: the HEVC fixture streams decoded on the GPU, every output
//! frame bit for bit equal to jellyfin-ffmpeg's decode (its framemd5).

use foxden_gpu::DecodedFrame;
use foxden_gpu::HevcDecoder;
use foxden_gpu::VideoDevice;
use foxden_gpu::VisibleRect;
use foxden_gpu::hevc::HevcPicture;
use foxden_gpu::hevc::HevcStream;
use foxden_gpu::hevc::StreamEvent;

use crate::common;

/// The part of `picture` its SPS's conformance window shows.
fn visible_rect(picture: &HevcPicture) -> VisibleRect {
    let rectangle = picture.sps().visible_rectangle();
    VisibleRect {
        left: rectangle.min.x,
        top: rectangle.min.y,
        width: rectangle.max.x - rectangle.min.x,
        height: rectangle.max.y - rectangle.min.y,
    }
}

/// The output frames of `data` decoded on the GPU.
struct Decoded {
    /// Each frame's visible part's MD5, as ffmpeg's framemd5 has them.
    checksums: Vec<String>,
    last: Option<DecodedFrame>,
}

/// Decodes `name` on the GPU and checks every output frame; returns
/// the last frame read.
fn check_decode(name: &str) -> Option<DecodedFrame> {
    let device = common::video_device()?;
    let data = std::fs::read(common::fixture(name, "hevc")).expect("fixture stream");
    let decoded = decode(&device, &data);
    let expected = common::frame_checksums(name);
    assert_eq!(
        decoded.checksums.len(),
        expected.len(),
        "{name}: frame count"
    );
    for index in 0..expected.len() {
        assert_eq!(
            decoded.checksums[index], expected[index],
            "{name}: frame {index} differs from ffmpeg's"
        );
    }
    decoded.last
}

fn decode(device: &VideoDevice, data: &[u8]) -> Decoded {
    let mut stream = HevcStream::new();
    stream.push(0, data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");

    let mut decoder: Option<HevcDecoder<'_>> = None;
    let mut visible = None;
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
                        Some(HevcDecoder::new(device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                let planar = frame.to_planar(visible.expect("a picture was decoded first"));
                actual.push(common::md5_hex(&planar));
                last = Some(frame);
            }
        }
    }
    Decoded {
        checksums: actual,
        last,
    }
}

#[test]
fn dolby_vision_rpu_units_are_skipped() {
    /// A NAL unit of type 62 (a Dolby Vision RPU's), layer 0.
    const RPU: [u8; 8] = [0, 0, 1, 62 << 1, 1, 0x19, 0x08, 0x80];
    let Some(device) = common::video_device() else {
        return;
    };
    let name = "hevc_main_bframes";
    let data = std::fs::read(common::fixture(name, "hevc")).expect("fixture stream");
    let units = common::nal_units(&data);
    let mut with_rpus = Vec::with_capacity(data.len() + units.len() * RPU.len());
    for (index, unit) in units.iter().enumerate() {
        let start = if index == 0 { 0 } else { unit.start - 3 };
        let end = units
            .get(index + 1)
            .map_or(data.len(), |next| next.start - 3);
        with_rpus.extend_from_slice(&data[start..end]);
        if unit.kind < 32 {
            with_rpus.extend_from_slice(&RPU);
        }
    }
    assert_eq!(
        decode(&device, &with_rpus).checksums,
        common::frame_checksums(name),
        "the stream decodes as without its RPUs"
    );
}

#[test]
fn b_pyramid_decodes_bit_exact() {
    check_decode("hevc_main_bframes");
}

#[test]
fn open_gop_decodes_bit_exact() {
    check_decode("hevc_open_gop");
}

#[test]
fn slices_and_cropping_decode_bit_exact() {
    check_decode("hevc_slices_cropped");
}

#[test]
fn wavefronts_decode_bit_exact() {
    check_decode("hevc_wavefronts");
}

#[test]
fn main10_decodes_bit_exact_to_p010() {
    let frame = check_decode("hevc_main10");
    assert!(
        frame.is_none() || matches!(frame, Some(DecodedFrame::P010(_))),
        "10-bit pictures read back as P010"
    );
}

#[test]
fn hdr10_decodes_bit_exact() {
    check_decode("hevc_hdr10");
}

#[test]
fn default_scaling_lists_decode_bit_exact() {
    let data = std::fs::read(common::fixture("hevc_scaling_lists", "hevc")).expect("fixture");
    let mut stream = HevcStream::new();
    stream.push(0, &data).expect("the stream parses");
    let Some(StreamEvent::Decode(picture)) = stream.next_event() else {
        panic!("the first event decodes a picture");
    };
    let sps = picture.sps();
    assert!(
        sps.scaling_list_enabled_flag && !sps.scaling_list_data_present_flag,
        "the clip uses the default scaling lists"
    );
    check_decode("hevc_scaling_lists");
}

#[test]
fn a_stream_cut_at_a_cra_picture_decodes_its_tail_bit_exact() {
    let Some(device) = common::video_device() else {
        return;
    };
    let data = std::fs::read(common::fixture("hevc_open_gop", "hevc")).expect("fixture stream");
    let decoded = decode(&device, &common::cut_at_second_cra(&data));
    // The CRA picture's leading pictures come before it in output order,
    // so the cut outputs exactly the full stream's last frames.
    let expected = common::frame_checksums("hevc_open_gop");
    assert!(
        !decoded.checksums.is_empty() && decoded.checksums.len() < expected.len(),
        "a part of the stream"
    );
    let tail = &expected[expected.len() - decoded.checksums.len()..];
    assert_eq!(
        decoded.checksums, tail,
        "the cut's frames are ffmpeg's last ones"
    );
}
