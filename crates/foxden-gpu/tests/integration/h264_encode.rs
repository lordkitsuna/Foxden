//! P16.5a: pictures decoded, scaled by the libplacebo stage and encoded
//! with Vulkan Video, then decoded again and compared with what went in.

use foxden_gpu::EncodeSettings;
use foxden_gpu::EncodedFrame;
use foxden_gpu::FrameRate;
use foxden_gpu::H264Decoder;
use foxden_gpu::H264Encoder;
use foxden_gpu::Nv12Frame;
use foxden_gpu::PictureColour;
use foxden_gpu::PictureKind;
use foxden_gpu::PlaceboStage;
use foxden_gpu::RateControl;
use foxden_gpu::SourcePicture;
use foxden_gpu::VideoColour;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::StreamEvent;

use crate::common;

/// What went into the encoder and what came out.
struct Encoded {
    /// The pictures as rendered, visible part as planar 4:2:0.
    inputs: Vec<Vec<u8>>,
    frames: Vec<EncodedFrame>,
}

/// Decodes `name`, renders each picture at the encoder's size and
/// encodes it with `settings`.
fn encode_fixture(name: &str, settings: &EncodeSettings) -> Option<Encoded> {
    let device = common::video_device()?;
    assert!(device.can_encode(), "the test device encodes");
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let errors = PlaceboStage::logged_errors();
    let mut encoder = H264Encoder::new(&device, settings).expect("an encoder");
    let mut frame = stage.new_h264_frame(&encoder).expect("an encoder frame");
    let data = std::fs::read(common::fixture(name, "h264")).expect("fixture stream");
    let mut stream = H264Stream::new();
    stream.push(0, &data).expect("the stream parses");
    stream.finish().expect("the stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<H264Decoder<'_>> = None;
    let mut visible = None;
    let mut encoded = Encoded {
        inputs: Vec::new(),
        frames: Vec::new(),
    };
    let picture_rect = VisibleRect {
        left: 0,
        top: 0,
        width: settings.width,
        height: settings.height,
    };
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                if decoder.is_none() {
                    decoder =
                        Some(H264Decoder::new(&device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(common::visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_ref().expect("a picture was decoded first");
                let visible = visible.expect("a picture was decoded first");
                stage
                    .render(
                        &SourcePicture::new(
                            &decoder.output_image(slot).expect("the slot exists"),
                            visible,
                            PictureColour::from(VideoColour::BT709),
                        ),
                        &mut frame,
                        settings.colour,
                        &[],
                    )
                    .expect("libplacebo renders");
                let input = frame.read().expect("the rendered frame reads back");
                encoded.inputs.push(input.to_planar(picture_rect));
                let output = encoder
                    .encode(&mut frame, PictureKind::Any)
                    .expect("the frame encodes");
                encoded.frames.push(output);
            }
        }
    }
    // A frame with padding below its picture (136 rows coded as 144):
    // libplacebo clears it, which needs the frame to take transfers.
    assert_eq!(
        PlaceboStage::logged_errors(),
        errors,
        "{name}: libplacebo logged no error"
    );
    Some(encoded)
}

/// Decodes an Annex B stream on the GPU: each output picture's visible
/// part as planar 4:2:0, and the visible rectangle.
fn decode_stream(data: &[u8]) -> (Vec<Vec<u8>>, VisibleRect) {
    let device = common::video_device().expect("a device (the encode ran)");
    let mut stream = H264Stream::new();
    stream.push(0, data).expect("our stream parses");
    stream.finish().expect("our stream ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<H264Decoder<'_>> = None;
    let mut visible = None;
    let mut pictures = Vec::new();
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                if decoder.is_none() {
                    decoder =
                        Some(H264Decoder::new(&device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(common::visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("our picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_mut().expect("a picture was decoded first");
                let frame: Nv12Frame = decoder.read_output(slot).expect("the frame reads back");
                pictures.push(frame.to_planar(visible.expect("decoded first")));
            }
        }
    }
    (pictures, visible.expect("a picture"))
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
        // Not whole macroblocks: the SPS crops 192x144 to this.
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

#[test]
fn encoded_pictures_decode_close_to_the_input() {
    let settings = settings(RateControl::ConstantQuantiser { qp: 20 });
    let Some(encoded) = encode_fixture("h264_baseline", &settings) else {
        return;
    };
    let keyframes: Vec<usize> = (0..encoded.frames.len())
        .filter(|index| encoded.frames[*index].keyframe)
        .collect();
    assert_eq!(keyframes, [0, 12], "an IDR picture every 12");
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
}

/// The bits one second (24 pictures) takes with `rate_control`.
fn one_second(rate_control: RateControl) -> Option<u64> {
    let encoded = encode_fixture("h264_baseline", &settings(rate_control))?;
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
    // Measured 430 kbit on RADV: one second is short for rate control.
    assert!(
        bits > target / 2 && bits < target * 3 / 2,
        "{bits} bits for one second at {target} bit/s"
    );
}

#[test]
fn variable_bitrate_lands_near_its_target() {
    let target = 400_000;
    let Some(bits) = one_second(RateControl::VariableBitrate {
        average_bits_per_second: target,
        max_bits_per_second: target * 2,
    }) else {
        return;
    };
    assert!(
        bits > target / 2 && bits < target * 3 / 2,
        "{bits} bits for one second at {target} bit/s on average"
    );
}
