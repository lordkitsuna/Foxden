//! P16.9a: pictures decoded, scaled by the libplacebo stage and encoded
//! to HEVC with Vulkan Video, then decoded again (on the GPU, and by
//! jellyfin-ffmpeg when it is installed) and compared with what went in.

use foxden_gpu::EncodeSettings;
use foxden_gpu::FrameRate;
use foxden_gpu::HevcDecoder;
use foxden_gpu::RateControl;
use foxden_gpu::VideoColour;
use foxden_gpu::VisibleRect;
use foxden_gpu::hevc::HevcPicture;
use foxden_gpu::hevc::HevcStream;
use foxden_gpu::hevc::StreamEvent;

use crate::common;
use crate::encoded;
use crate::encoded::Encoded;
use crate::encoded::TestCodec;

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

/// Decodes an Annex B HEVC stream on the GPU: each output picture's
/// visible part as planar 4:2:0, and the visible rectangle.
fn decode_stream(data: &[u8]) -> (Vec<Vec<u8>>, VisibleRect) {
    let device = common::video_device().expect("a device (the encode ran)");
    let mut stream = HevcStream::new();
    stream.push(0, data).expect("our stream parses");
    stream.finish().expect("our stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<HevcDecoder<'_>> = None;
    let mut visible = None;
    let mut pictures = Vec::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    HevcDecoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                visible = Some(visible_rect(&picture));
                decoder.decode(&picture).expect("our picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                pictures.push(frame.to_planar(visible.expect("decoded first")));
            }
        }
    }
    (pictures, visible.expect("a picture"))
}

fn settings(rate_control: RateControl) -> EncodeSettings {
    EncodeSettings {
        // Not whole coding blocks: the SPS crops the coded picture to
        // this.
        width: 192,
        height: 136,
        frame_rate: FrameRate {
            numerator: 24,
            denominator: 1,
        },
        keyframe_interval: 12,
        rate_control,
        colour: VideoColour::BT709,
        quality_level: 0,
    }
}

/// Decodes the stream on the GPU (and with ffmpeg, when installed) and
/// checks every picture comes out, cropped and close to the input.
fn check_decodes(encoded: &Encoded) {
    let stream = encoded.stream();
    let (decoded, visible) = decode_stream(&stream);
    assert_eq!(
        visible,
        VisibleRect {
            left: 0,
            top: 0,
            width: 192,
            height: 136
        },
        "cropped to the picture size"
    );
    assert_eq!(
        decoded.len(),
        encoded.inputs.len(),
        "every picture comes out"
    );
    for (index, (output, input)) in decoded.iter().zip(&encoded.inputs).enumerate() {
        let quality = encoded::psnr(output, input);
        assert!(quality > 35.0, "picture {index}: PSNR {quality:.1} dB");
    }
    let Some(ffmpeg) = encoded::ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found: the stream is not checked with its decoder");
        return;
    };
    let by_ffmpeg =
        encoded::ffmpeg_decode(&ffmpeg, &["-f", "hevc"], &stream, encoded.inputs[0].len());
    assert_eq!(by_ffmpeg, decoded, "ffmpeg decodes the same pictures");
}

#[test]
fn encoded_pictures_decode_close_to_the_input() {
    let settings = settings(RateControl::ConstantQuantiser { qp: 20 });
    let Some(encoded) = encoded::encode_baseline(TestCodec::Hevc, &settings, 1, &[]) else {
        return;
    };
    assert_eq!(encoded.keyframes(), [0, 12], "an IDR picture every 12");
    // 192x144 coded at 24 frames per second: level 2.
    assert_eq!(encoded.level, 60, "the stream's level");
    check_decodes(&encoded);
}

#[test]
fn long_streams_wrap_the_picture_order_and_take_forced_keyframes() {
    let settings = EncodeSettings {
        keyframe_interval: 1000,
        ..settings(RateControl::ConstantQuantiser { qp: 20 })
    };
    // 288 pictures, a keyframe asked for at 20: the 268 after it pass the
    // 256 the SPS's picture order count bits hold.
    let Some(encoded) = encoded::encode_baseline(TestCodec::Hevc, &settings, 12, &[20]) else {
        return;
    };
    assert_eq!(encoded.frames.len(), 288, "every pass's pictures");
    assert_eq!(encoded.keyframes(), [0, 20], "the keyframe asked for");
    check_decodes(&encoded);
}

/// The bits one second (24 pictures) takes with `rate_control`.
fn one_second(rate_control: RateControl) -> Option<u64> {
    let encoded = encoded::encode_baseline(TestCodec::Hevc, &settings(rate_control), 1, &[])?;
    let mut bytes = 0;
    for frame in &encoded.frames {
        bytes += frame.data.len();
    }
    Some(u64::try_from(bytes * 8).expect("a small stream"))
}

#[test]
fn constant_bitrate_lands_near_its_target() {
    let target = 400_000;
    let Some(bits) = one_second(RateControl::ConstantBitrate {
        bits_per_second: target,
    }) else {
        return;
    };
    assert!(
        bits > target / 2 && bits < target * 3 / 2,
        "{bits} bits for one second at {target} bit/s"
    );
}
