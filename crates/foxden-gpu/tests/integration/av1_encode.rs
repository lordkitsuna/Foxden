//! P16.9c: pictures decoded, scaled by the libplacebo stage and encoded
//! to AV1 with Vulkan Video, then decoded again (on the GPU, and by
//! jellyfin-ffmpeg's libdav1d when it is installed) and compared with
//! what went in.

use foxden_gpu::Av1Decoder;
use foxden_gpu::Av1Encoder;
use foxden_gpu::EncodeSettings;
use foxden_gpu::FrameRate;
use foxden_gpu::RateControl;
use foxden_gpu::VideoColour;
use foxden_gpu::VisibleRect;
use foxden_gpu::av1::Av1Stream;
use foxden_gpu::av1::StreamEvent;

use crate::encoded;
use crate::encoded::Encoded;
use crate::encoded::TestCodec;

/// Decodes our AV1 frames (one temporal unit each) on the GPU: each
/// output frame as planar 4:2:0, and the frame size.
fn decode_stream(encoded: &Encoded) -> (Vec<Vec<u8>>, VisibleRect) {
    let device = crate::common::video_device().expect("a device (the encode ran)");
    let mut stream = Av1Stream::new();
    for frame in &encoded.frames {
        stream.push(0, &frame.data).expect("our stream parses");
    }
    stream.finish().expect("our stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<Av1Decoder<'_>> = None;
    let mut visible = None;
    let mut pictures = Vec::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    Av1Decoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                let header = picture.header();
                visible = Some(VisibleRect {
                    left: 0,
                    top: 0,
                    width: header.upscaled_width,
                    height: header.frame_height,
                });
                decoder.decode(&picture).expect("our frame decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a frame was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                pictures.push(frame.to_planar(visible.expect("decoded first")));
            }
        }
    }
    (pictures, visible.expect("a frame"))
}

fn settings(rate_control: RateControl) -> EncodeSettings {
    EncodeSettings {
        // Whole blocks of the device's alignment (RADV: 64x16), but not
        // whole superblocks.
        width: 192,
        height: 144,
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

/// Decodes the stream on the GPU (and with libdav1d, when installed) and
/// checks every frame comes out, at the picture size and close to the
/// input.
fn check_decodes(encoded: &Encoded) {
    let (decoded, visible) = decode_stream(encoded);
    assert_eq!(
        visible,
        VisibleRect {
            left: 0,
            top: 0,
            width: 192,
            height: 144
        },
        "frames of the picture size"
    );
    assert_eq!(decoded.len(), encoded.inputs.len(), "every frame comes out");
    for (index, (output, input)) in decoded.iter().zip(&encoded.inputs).enumerate() {
        let quality = encoded::psnr(output, input);
        assert!(quality > 35.0, "frame {index}: PSNR {quality:.1} dB");
    }
    let Some(ffmpeg) = encoded::ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found: the stream is not checked with libdav1d");
        return;
    };
    let by_dav1d = encoded::ffmpeg_decode(
        &ffmpeg,
        &["-f", "obu", "-c:v", "libdav1d"],
        &encoded.stream(),
        encoded.inputs[0].len(),
    );
    assert_eq!(by_dav1d, decoded, "libdav1d decodes the same frames");
}

#[test]
fn encoded_frames_decode_close_to_the_input() {
    let settings = settings(RateControl::ConstantQuantiser { qp: 20 });
    let Some(encoded) = encoded::encode_baseline(TestCodec::Av1, &settings, 1, &[]) else {
        return;
    };
    assert_eq!(encoded.keyframes(), [0, 12], "a key frame every 12");
    // 192x144 at 24 frames per second: level 2.0.
    assert_eq!(encoded.level, 0, "the stream's level");
    let first = &encoded.frames[0].data;
    assert_eq!(
        first[..2],
        Av1Encoder::TEMPORAL_DELIMITER,
        "a temporal delimiter first"
    );
    // OBU type 1 (sequence header) with its size field.
    assert_eq!(first[2], 0x0A, "then the sequence header");
    check_decodes(&encoded);
}

#[test]
fn long_streams_wrap_the_order_hints_and_take_forced_key_frames() {
    let settings = EncodeSettings {
        keyframe_interval: 1000,
        ..settings(RateControl::ConstantQuantiser { qp: 20 })
    };
    // 288 frames, a key frame asked for at 20: the 268 after it pass the
    // 256 order hints hold.
    let Some(encoded) = encoded::encode_baseline(TestCodec::Av1, &settings, 12, &[20]) else {
        return;
    };
    assert_eq!(encoded.frames.len(), 288, "every pass's frames");
    assert_eq!(encoded.keyframes(), [0, 20], "the key frame asked for");
    check_decodes(&encoded);
}

#[test]
fn constant_bitrate_lands_near_its_target() {
    let target = 400_000;
    let rate_control = RateControl::ConstantBitrate {
        bits_per_second: target,
    };
    let Some(encoded) = encoded::encode_baseline(TestCodec::Av1, &settings(rate_control), 1, &[])
    else {
        return;
    };
    let bits = u64::try_from(encoded.stream().len() * 8).expect("a small stream");
    assert!(
        bits > target / 2 && bits < target * 3 / 2,
        "{bits} bits for one second at {target} bit/s"
    );
}

#[test]
fn sizes_the_device_would_pad_are_declined() {
    let Some(device) = crate::common::video_device() else {
        return;
    };
    // RADV codes 136 rows as 144, which AV1 cannot crop.
    let settings = EncodeSettings {
        height: 136,
        ..settings(RateControl::ConstantQuantiser { qp: 20 })
    };
    let Err(error) = Av1Encoder::new(&device, &settings) else {
        panic!("192x136 is taken");
    };
    assert!(error.to_string().contains("192x136"), "{error}");
}
