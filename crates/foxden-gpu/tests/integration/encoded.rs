//! What the encode tests share: `h264_baseline` decoded, rendered at an
//! encoder's size and encoded (`encode_baseline`), PSNR, and decoding
//! with jellyfin-ffmpeg.

use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use foxden_gpu::Av1Encoder;
use foxden_gpu::EncodeSettings;
use foxden_gpu::EncodedFrame;
use foxden_gpu::GpuError;
use foxden_gpu::H264Decoder;
use foxden_gpu::HevcEncoder;
use foxden_gpu::PictureColour;
use foxden_gpu::PictureKind;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::VideoColour;
use foxden_gpu::VideoDevice;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::StreamEvent;

use crate::common;

/// The codecs the tests encode with `encode_baseline`.
#[derive(Debug, Clone, Copy)]
pub enum TestCodec {
    Hevc,
    Av1,
}

/// An encoder of a `TestCodec`.
enum TestEncoder<'device> {
    Hevc(HevcEncoder<'device>),
    Av1(Av1Encoder<'device>),
}

impl<'device> TestEncoder<'device> {
    fn new(
        device: &'device VideoDevice,
        codec: TestCodec,
        settings: &EncodeSettings,
    ) -> Result<Self, GpuError> {
        Ok(match codec {
            TestCodec::Hevc => Self::Hevc(HevcEncoder::new(device, settings)?),
            TestCodec::Av1 => Self::Av1(Av1Encoder::new(device, settings)?),
        })
    }

    /// The stream's level as its codec writes it.
    fn level(&self) -> u8 {
        match self {
            Self::Hevc(encoder) => encoder.level_idc(),
            Self::Av1(encoder) => encoder.seq_level_idx(),
        }
    }

    fn new_frame<'stage>(
        &self,
        stage: &'stage PlaceboStage<'_>,
    ) -> Result<ScaledFrame<'stage>, GpuError> {
        match self {
            Self::Hevc(encoder) => stage.new_hevc_frame(encoder),
            Self::Av1(encoder) => stage.new_av1_frame(encoder),
        }
    }

    fn encode(
        &mut self,
        frame: &mut ScaledFrame<'_>,
        kind: PictureKind,
    ) -> Result<EncodedFrame, GpuError> {
        match self {
            Self::Hevc(encoder) => encoder.encode(frame, kind),
            Self::Av1(encoder) => encoder.encode(frame, kind),
        }
    }
}

/// What went into the encoder and what came out.
pub struct Encoded {
    /// The pictures as rendered, visible part as planar 4:2:0.
    pub inputs: Vec<Vec<u8>>,
    pub frames: Vec<EncodedFrame>,
    /// The encoder's `level()`.
    pub level: u8,
}

impl Encoded {
    /// The keyframes' indexes.
    pub fn keyframes(&self) -> Vec<usize> {
        (0..self.frames.len())
            .filter(|index| self.frames[*index].keyframe)
            .collect()
    }

    /// The frames one after another.
    pub fn stream(&self) -> Vec<u8> {
        let mut stream = Vec::new();
        for frame in &self.frames {
            stream.extend_from_slice(&frame.data);
        }
        stream
    }
}

/// Decodes `h264_baseline` `passes` times over, renders each picture at
/// the encoder's size and encodes it to `codec` with `settings`, as a
/// keyframe at the indexes in `keyframes`; `None` without a device.
pub fn encode_baseline(
    codec: TestCodec,
    settings: &EncodeSettings,
    passes: usize,
    keyframes: &[usize],
) -> Option<Encoded> {
    let device = common::video_device()?;
    assert!(device.can_encode(), "the test device encodes");
    let stage = PlaceboStage::new(&device).expect("libplacebo takes the device");
    let mut encoder = TestEncoder::new(&device, codec, settings).expect("an encoder");
    let mut frame = encoder.new_frame(&stage).expect("an encoder frame");
    let data = std::fs::read(common::fixture("h264_baseline", "h264")).expect("fixture stream");
    let mut encoded = Encoded {
        inputs: Vec::new(),
        frames: Vec::new(),
        level: encoder.level(),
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
                    let image = decoder.output_image(slot).expect("the slot exists");
                    let colour = PictureColour::from(VideoColour::BT709);
                    let picture = SourcePicture::new(&image, visible, colour);
                    stage
                        .render(&picture, &mut frame, settings.colour, &[])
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

/// jellyfin-ffmpeg's ffmpeg, if installed (`JELLYFIN_FFMPEG_DIR`).
pub fn ffmpeg() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?).join("ffmpeg");
    path.exists().then_some(path)
}

/// Decodes `data` with ffmpeg (`input` names the format and decoder,
/// software only), as planar 4:2:0 pictures of `picture_size` bytes;
/// fails on any decoding error.
pub fn ffmpeg_decode(
    ffmpeg: &PathBuf,
    input: &[&str],
    data: &[u8],
    picture_size: usize,
) -> Vec<Vec<u8>> {
    use std::io::Write;

    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-xerror"])
        .args(input)
        .args(["-i", "pipe:0"])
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

/// The PSNR of `actual` against `expected` (8-bit samples), in dB.
pub fn psnr(actual: &[u8], expected: &[u8]) -> f64 {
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
