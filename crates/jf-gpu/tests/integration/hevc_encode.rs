//! P16.9a: pictures decoded, scaled by the libplacebo stage and encoded
//! to HEVC with Vulkan Video, then decoded again (on the GPU, and by
//! jellyfin-ffmpeg when it is installed) and compared with what went in.

use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use jf_gpu::EncodeSettings;
use jf_gpu::EncodedFrame;
use jf_gpu::FrameRate;
use jf_gpu::H264Decoder;
use jf_gpu::HevcDecoder;
use jf_gpu::HevcEncoder;
use jf_gpu::PictureColour;
use jf_gpu::PictureKind;
use jf_gpu::PlaceboStage;
use jf_gpu::RateControl;
use jf_gpu::VideoColour;
use jf_gpu::VisibleRect;
use jf_gpu::h264::H264Stream;
use jf_gpu::h264::StreamEvent;
use jf_gpu::hevc::HevcPicture;
use jf_gpu::hevc::HevcStream;
use jf_gpu::hevc::StreamEvent as HevcEvent;

use crate::common;

/// What went into the encoder and what came out.
struct Encoded {
    /// The pictures as rendered, visible part as planar 4:2:0.
    inputs: Vec<Vec<u8>>,
    frames: Vec<EncodedFrame>,
    level_idc: u8,
}

/// Decodes `h264_baseline` `passes` times over, renders each picture at
/// the encoder's size and encodes it to HEVC with `settings`, as a
/// keyframe at the indexes in `keyframes`.
fn encode_fixture(
    settings: &EncodeSettings,
    passes: usize,
    keyframes: &[usize],
) -> Option<Encoded> {
    let device = common::video_device()?;
    assert!(device.can_encode(), "the test device encodes");
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let mut encoder = HevcEncoder::new(&device, settings).expect("an encoder");
    let mut frame = stage.new_hevc_frame(&encoder).expect("an encoder frame");
    let data = std::fs::read(common::fixture("h264_baseline", "h264")).expect("fixture stream");
    let mut encoded = Encoded {
        inputs: Vec::new(),
        frames: Vec::new(),
        level_idc: encoder.level_idc(),
    };
    let picture_rect = VisibleRect {
        left: 0,
        top: 0,
        width: settings.width,
        height: settings.height,
    };
    for _ in 0..passes {
        let mut stream = H264Stream::new();
        stream.push(0, &data).expect("the stream parses");
        stream.finish().expect("the stream ends");
        let slot_count = stream.slot_count().expect("a sequence");
        let mut decoder: Option<H264Decoder<'_>> = None;
        let mut visible = None;
        while let Some(event) = stream.next_event() {
            match event {
                StreamEvent::Decode(picture) => {
                    let decoder = decoder.get_or_insert_with(|| {
                        H264Decoder::new(&device, &picture, slot_count).expect("a decoder")
                    });
                    visible = Some(common::visible_rect(&picture));
                    decoder.decode(&picture).expect("the picture decodes");
                }
                StreamEvent::Output { slot, .. } => {
                    let decoder = decoder.as_ref().expect("a picture was decoded first");
                    let visible = visible.expect("a picture was decoded first");
                    stage
                        .render(
                            &decoder.output_image(slot).expect("the slot exists"),
                            visible,
                            PictureColour::from(VideoColour::BT709),
                            None,
                            &mut frame,
                            settings.colour,
                        )
                        .expect("libplacebo renders");
                    let input = frame.read().expect("the rendered frame reads back");
                    encoded.inputs.push(input.to_planar(picture_rect));
                    let kind = if keyframes.contains(&encoded.frames.len()) {
                        PictureKind::Keyframe
                    } else {
                        PictureKind::Any
                    };
                    let output = encoder.encode(&mut frame, kind).expect("the frame encodes");
                    encoded.frames.push(output);
                }
            }
        }
    }
    Some(encoded)
}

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
            HevcEvent::Decode(picture) => {
                let decoder = decoder.get_or_insert_with(|| {
                    HevcDecoder::new(&device, &picture, slot_count).expect("a decoder")
                });
                visible = Some(visible_rect(&picture));
                decoder.decode(&picture).expect("our picture decodes");
            }
            HevcEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame = decoder.read_output(slot).expect("the frame reads back");
                pictures.push(frame.to_planar(visible.expect("decoded first")));
            }
        }
    }
    (pictures, visible.expect("a picture"))
}

/// jellyfin-ffmpeg's ffmpeg, if installed (`JELLYFIN_FFMPEG_DIR`).
fn ffmpeg() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?).join("ffmpeg");
    path.exists().then_some(path)
}

/// Decodes the stream with ffmpeg's own HEVC decoder (no hardware), as
/// planar 4:2:0 pictures of `picture_size` bytes; fails on any decoding
/// error.
fn ffmpeg_decode(ffmpeg: &PathBuf, data: &[u8], picture_size: usize) -> Vec<Vec<u8>> {
    use std::io::Write;

    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-xerror", "-f", "hevc", "-i", "pipe:0"])
        .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ffmpeg runs");
    let mut stdin = child.stdin.take().expect("a pipe");
    // Written while ffmpeg's output is read, so neither pipe fills up.
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(data).expect("ffmpeg reads the stream"));
        child.wait_with_output().expect("ffmpeg finishes")
    });
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "ffmpeg decodes our stream cleanly: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
        .stdout
        .chunks(picture_size)
        .map(<[u8]>::to_vec)
        .collect()
}

fn psnr(actual: &[u8], expected: &[u8]) -> f64 {
    assert_eq!(actual.len(), expected.len(), "picture sizes");
    let mut squared = 0.0;
    for (a, b) in actual.iter().zip(expected) {
        let difference = f64::from(*a) - f64::from(*b);
        squared += difference * difference;
    }
    let mean = squared / f64::from(u32::try_from(actual.len()).expect("a small picture"));
    if mean == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 / mean).log10()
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
    }
}

/// The stream's keyframe indexes.
fn keyframes(encoded: &Encoded) -> Vec<usize> {
    (0..encoded.frames.len())
        .filter(|index| encoded.frames[*index].keyframe)
        .collect()
}

/// Decodes the stream on the GPU (and with ffmpeg, when installed) and
/// checks every picture comes out, cropped and close to the input.
fn check_decodes(encoded: &Encoded) {
    let mut stream = Vec::new();
    for frame in &encoded.frames {
        stream.extend_from_slice(&frame.data);
    }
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
        let quality = psnr(output, input);
        assert!(quality > 35.0, "picture {index}: PSNR {quality:.1} dB");
    }
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found: the stream is not checked with its decoder");
        return;
    };
    let by_ffmpeg = ffmpeg_decode(&ffmpeg, &stream, encoded.inputs[0].len());
    assert_eq!(by_ffmpeg, decoded, "ffmpeg decodes the same pictures");
}

#[test]
fn encoded_pictures_decode_close_to_the_input() {
    let settings = settings(RateControl::ConstantQuantiser { qp: 20 });
    let Some(encoded) = encode_fixture(&settings, 1, &[]) else {
        return;
    };
    assert_eq!(keyframes(&encoded), [0, 12], "an IDR picture every 12");
    // 192x144 coded at 24 frames per second: level 2.
    assert_eq!(encoded.level_idc, 60, "the stream's level");
    check_decodes(&encoded);
}

#[test]
fn long_streams_wrap_the_picture_order_and_take_forced_keyframes() {
    let settings = EncodeSettings {
        keyframe_interval: 1000,
        ..settings(RateControl::ConstantQuantiser { qp: 20 })
    };
    // 288 pictures: past the 256 the SPS's picture order count bits
    // hold, after the keyframe asked for at 100.
    let Some(encoded) = encode_fixture(&settings, 12, &[100]) else {
        return;
    };
    assert_eq!(encoded.frames.len(), 288, "every pass's pictures");
    assert_eq!(keyframes(&encoded), [0, 100], "the keyframe asked for");
    check_decodes(&encoded);
}

/// The bits one second (24 pictures) takes with `rate_control`.
fn one_second(rate_control: RateControl) -> Option<u64> {
    let encoded = encode_fixture(&settings(rate_control), 1, &[])?;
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
