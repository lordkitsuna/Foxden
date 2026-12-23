//! Encode quality levels: a level past the device's is refused, the
//! highest encodes a stream that decodes close to its input, and the
//! benchmark `scripts/bench-gpu-quality-levels.py` runs (ignored here)
//! encoding a reference at every level the device offers.

use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use foxden_gpu::Av1Encoder;
use foxden_gpu::EncodeSettings;
use foxden_gpu::FrameRate;
use foxden_gpu::GpuError;
use foxden_gpu::H264Decoder;
use foxden_gpu::H264Encoder;
use foxden_gpu::HevcEncoder;
use foxden_gpu::PictureColour;
use foxden_gpu::PictureKind;
use foxden_gpu::PlaceboStage;
use foxden_gpu::RateControl;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::VideoColour;
use foxden_gpu::VideoDevice;
use foxden_gpu::h264::H264Stream;
use foxden_gpu::h264::StreamEvent;

use crate::common;
use crate::encoded;
use crate::encoded::TestCodec;

/// The codecs the benchmark encodes.
#[derive(Debug, Clone, Copy)]
enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    /// The name in output files, also their extension.
    fn name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
        }
    }
}

enum Encoder<'device> {
    H264(H264Encoder<'device>),
    Hevc(HevcEncoder<'device>),
    Av1(Av1Encoder<'device>),
}

impl<'device> Encoder<'device> {
    fn new(
        device: &'device VideoDevice,
        codec: Codec,
        settings: &EncodeSettings,
    ) -> Result<Self, GpuError> {
        Ok(match codec {
            Codec::H264 => Self::H264(H264Encoder::new(device, settings)?),
            Codec::Hevc => Self::Hevc(HevcEncoder::new(device, settings)?),
            Codec::Av1 => Self::Av1(Av1Encoder::new(device, settings)?),
        })
    }

    /// The parameter sets or sequence header the driver writes.
    fn header(&self) -> &[u8] {
        match self {
            Self::H264(encoder) => encoder.header(),
            Self::Hevc(encoder) => encoder.header(),
            Self::Av1(encoder) => encoder.header(),
        }
    }

    fn quality_levels(&self) -> u32 {
        match self {
            Self::H264(encoder) => encoder.quality_levels(),
            Self::Hevc(encoder) => encoder.quality_levels(),
            Self::Av1(encoder) => encoder.quality_levels(),
        }
    }

    fn new_frame<'stage>(
        &self,
        stage: &'stage PlaceboStage<'_>,
    ) -> Result<ScaledFrame<'stage>, GpuError> {
        match self {
            Self::H264(encoder) => stage.new_h264_frame(encoder),
            Self::Hevc(encoder) => stage.new_hevc_frame(encoder),
            Self::Av1(encoder) => stage.new_av1_frame(encoder),
        }
    }

    fn encode(&mut self, frame: &mut ScaledFrame<'_>) -> Result<Vec<u8>, GpuError> {
        let encoded = match self {
            Self::H264(encoder) => encoder.encode(frame, PictureKind::Any)?,
            Self::Hevc(encoder) => encoder.encode(frame, PictureKind::Any)?,
            Self::Av1(encoder) => encoder.encode(frame, PictureKind::Any)?,
        };
        Ok(encoded.data)
    }
}

/// Capped as our HLS playbacks are (average and peak at the client's
/// bit rate), a keyframe every ten seconds.
fn settings(
    width: u32,
    height: u32,
    frame_rate: FrameRate,
    bits_per_second: u64,
) -> EncodeSettings {
    EncodeSettings {
        width,
        height,
        frame_rate,
        keyframe_interval: frame_rate.numerator.div_ceil(frame_rate.denominator) * 10,
        rate_control: RateControl::VariableBitrate {
            average_bits_per_second: bits_per_second,
            max_bits_per_second: bits_per_second,
        },
        colour: VideoColour::BT709,
        quality_level: 0,
    }
}

fn twenty_four() -> FrameRate {
    FrameRate {
        numerator: 24,
        denominator: 1,
    }
}

#[test]
fn a_level_past_the_devices_is_refused() {
    let Some(device) = common::video_device() else {
        return;
    };
    for codec in [Codec::H264, Codec::Hevc] {
        let mut settings = settings(192, 136, twenty_four(), 1_000_000);
        let levels = Encoder::new(&device, codec, &settings)
            .expect("an encoder")
            .quality_levels();
        assert!(levels >= 1, "{codec:?}: level 0 at least");
        settings.quality_level = levels;
        assert!(
            matches!(
                Encoder::new(&device, codec, &settings),
                Err(GpuError::NotSupported(_))
            ),
            "{codec:?}: level {levels} is past the device's"
        );
    }
}

/// A playback picks each segment's level, while its init segment holds
/// the parameter sets of the first encoder, opened at level 0.
#[test]
fn parameter_sets_do_not_depend_on_the_level() {
    let Some(device) = common::video_device() else {
        return;
    };
    for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
        // 1280x720: whole AV1 blocks on every device we know.
        let mut settings = settings(1280, 720, twenty_four(), 3_000_000);
        let first = match Encoder::new(&device, codec, &settings) {
            Ok(encoder) => encoder,
            Err(GpuError::NotSupported(why)) => {
                eprintln!("{codec:?} not encoded here: {why}");
                continue;
            }
            Err(error) => panic!("an encoder: {error}"),
        };
        for level in 1..first.quality_levels() {
            settings.quality_level = level;
            let other = Encoder::new(&device, codec, &settings).expect("an encoder");
            assert_eq!(
                other.header(),
                first.header(),
                "{codec:?}: level {level}'s parameter sets"
            );
        }
    }
}

#[test]
fn the_highest_level_encodes_a_stream_that_decodes() {
    let Some(device) = common::video_device() else {
        return;
    };
    let mut settings = settings(192, 136, twenty_four(), 1_000_000);
    settings.quality_level = HevcEncoder::new(&device, &settings)
        .expect("an encoder")
        .quality_levels()
        - 1;
    drop(device);
    let encoded = encoded::encode_baseline(TestCodec::Hevc, &settings, 1, &[])
        .expect("a device, found above");
    let Some(ffmpeg) = encoded::ffmpeg() else {
        eprintln!("jellyfin-ffmpeg not found: the stream is not decoded");
        return;
    };
    let decoded = encoded::ffmpeg_decode(
        &ffmpeg,
        &["-f", "hevc", "-c:v", "hevc"],
        &encoded.stream(),
        192 * 136 * 3 / 2,
    );
    assert_eq!(decoded.len(), encoded.inputs.len(), "every picture");
    for (index, (output, input)) in decoded.iter().zip(&encoded.inputs).enumerate() {
        let quality = encoded::psnr(output, input);
        assert!(quality > 35.0, "picture {index}: PSNR {quality:.1} dB");
    }
}

/// One line of the benchmark's jobs file: the reference (Annex B H.264),
/// the output files' stem, the frame rate, the bit rate and the size.
struct Job {
    reference: PathBuf,
    stem: String,
    settings: EncodeSettings,
}

impl Job {
    fn parse(line: &str) -> Self {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [
            reference,
            stem,
            numerator,
            denominator,
            bits_per_second,
            width,
            height,
        ] = parts[..]
        else {
            panic!("a job line: {line}");
        };
        let number = |text: &str| -> u32 { text.parse().expect("a number") };
        Self {
            reference: PathBuf::from(reference),
            stem: stem.to_owned(),
            settings: settings(
                number(width),
                number(height),
                FrameRate {
                    numerator: number(numerator),
                    denominator: number(denominator),
                },
                bits_per_second.parse().expect("a bit rate"),
            ),
        }
    }
}

/// What one encode made: the stream, its pictures and the time spent in
/// the encoder.
struct Encode {
    stream: Vec<u8>,
    pictures: u32,
    encoding: Duration,
}

/// Decodes `reference` on the GPU, renders each picture at the
/// encoder's size and encodes it to `codec` with `settings`, timing
/// only the encodes.
fn encode(
    device: &VideoDevice,
    reference: &[u8],
    codec: Codec,
    settings: &EncodeSettings,
) -> Encode {
    let stage = PlaceboStage::new(device).expect("libplacebo takes the device");
    let mut encoder = Encoder::new(device, codec, settings).expect("an encoder");
    let mut frame = encoder.new_frame(&stage).expect("an encoder frame");
    let mut stream = H264Stream::new();
    stream.push(0, reference).expect("the reference parses");
    stream.finish().expect("the reference ends");
    let slot_count = stream.slot_count().expect("a sequence");
    let mut decoder: Option<H264Decoder<'_>> = None;
    let mut visible = None;
    let mut made = Encode {
        stream: Vec::new(),
        pictures: 0,
        encoding: Duration::ZERO,
    };
    while let Some(event) = stream.next_event() {
        match event {
            StreamEvent::Decode(picture) => {
                if decoder.is_none() {
                    decoder =
                        Some(H264Decoder::new(device, &picture, slot_count).expect("a decoder"));
                }
                visible = Some(common::visible_rect(&picture));
                let decoder = decoder.as_mut().expect("made above");
                decoder.decode(&picture).expect("the picture decodes");
            }
            StreamEvent::Output { slot, .. } => {
                let decoder = decoder.as_ref().expect("a picture was decoded first");
                stage
                    .render(
                        &SourcePicture::new(
                            &decoder.output_image(slot).expect("the slot exists"),
                            visible.expect("a picture was decoded first"),
                            PictureColour::from(VideoColour::BT709),
                        ),
                        &mut frame,
                        settings.colour,
                        &[],
                    )
                    .expect("libplacebo renders");
                let started = Instant::now();
                let data = encoder.encode(&mut frame).expect("the picture encodes");
                made.encoding += started.elapsed();
                made.stream.extend_from_slice(&data);
                made.pictures += 1;
            }
        }
    }
    made
}

/// The benchmark: every job's reference encoded to each codec in
/// `FOXDEN_QUALITY_CODECS` (default `h264,hevc,av1`) at every quality
/// level, written as `<stem>.<codec>-q<level>.<codec>` (AV1 as an OBU
/// stream); prints `ENCODED <path> <pictures per second in the
/// encoder>` for each, and `DECLINED <stem> <codec> <why>` where the
/// device does not encode that size.
#[test]
#[ignore = "a benchmark: scripts/bench-gpu-quality-levels.py runs it"]
fn encode_at_every_level() {
    let Some(jobs) = std::env::var_os("FOXDEN_QUALITY_JOBS") else {
        eprintln!("FOXDEN_QUALITY_JOBS names no jobs file");
        return;
    };
    let Some(device) = common::video_device() else {
        return;
    };
    let jobs = std::fs::read_to_string(jobs).expect("the jobs file");
    let wanted = std::env::var("FOXDEN_QUALITY_CODECS").unwrap_or_default();
    let codecs: Vec<Codec> = [Codec::H264, Codec::Hevc, Codec::Av1]
        .into_iter()
        .filter(|codec| wanted.is_empty() || wanted.split(',').any(|name| name == codec.name()))
        .collect();
    for line in jobs.lines() {
        let job = Job::parse(line);
        let reference = std::fs::read(&job.reference).expect("the reference");
        for &codec in &codecs {
            let levels = match Encoder::new(&device, codec, &job.settings) {
                Ok(encoder) => encoder.quality_levels(),
                Err(GpuError::NotSupported(why)) => {
                    println!("DECLINED {} {} {why}", job.stem, codec.name());
                    continue;
                }
                Err(error) => panic!("an encoder: {error}"),
            };
            for level in 0..levels {
                let settings = EncodeSettings {
                    quality_level: level,
                    ..job.settings
                };
                let made = encode(&device, &reference, codec, &settings);
                let name = codec.name();
                let path = format!("{}.{name}-q{level}.{name}", job.stem);
                std::fs::write(&path, &made.stream).expect("the output written");
                let speed = f64::from(made.pictures) / made.encoding.as_secs_f64();
                println!("ENCODED {path} {speed:.1}");
            }
        }
    }
}
