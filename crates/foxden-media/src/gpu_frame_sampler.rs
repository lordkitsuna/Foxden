//! `GpuFrameSampler`: the pictures at a video's sample points, decoded
//! and scaled on the GPU (H.264, HEVC, AV1 or VP9 in Matroska or MP4),
//! read back as RGB.
//!
//! Each point seeks to its keyframe and decodes only what it needs: the
//! keyframe alone, or the pictures up to the one shown at the point.
//! HDR is tone mapped to BT.709 as transcodes are.

use std::path::Path;

use foxden_core::ticks;
use foxden_gpu::DecodeError;
use foxden_gpu::FilmGrain;
use foxden_gpu::HdrMetadata;
use foxden_gpu::Nv12Frame;
use foxden_gpu::PictureColour;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::VideoColour;
use foxden_gpu::VideoDevice;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::DpbSlot;
use foxden_probe::Packet;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedItem;
use foxden_probe::Rational;

use crate::colour_codes::ColourCodes;
use crate::gpu_encode_settings;
use crate::gpu_transcode;
use crate::gpu_transcode::GpuTranscode;
use crate::gpu_transcode::SampleFraming;
use crate::remux_error::RemuxError;
use crate::remux_track;
use crate::sample_point::RgbFrame;
use crate::sample_point::SamplePoint;
use crate::sample_point::SampledPoint;
use crate::sample_point::ThumbnailSize;
use crate::source_decoder::SourceDecoder;
use crate::source_demuxer::SourceDemuxer;
use crate::source_stream::SourceEvent;
use crate::source_stream::SourceStream;

/// Packets read past the point's time when decoding up to it, for
/// pictures stored out of order (B-frames).
const REORDER_PACKETS: usize = 16;

/// Thumbnails are full-range BT.709, so RGB is a plain matrix away.
const THUMBNAIL_COLOUR: VideoColour = VideoColour {
    full_range: true,
    ..VideoColour::BT709
};

/// A video opened for sampling.
pub struct GpuFrameSampler {
    demuxer: SourceDemuxer,
    stream: usize,
    codec: String,
    framing: SampleFraming,
    time_base: Rational,
    source_colour: VideoColour,
    tone_mapping: ToneMapAlgorithm,
}

/// A picture the stream showed, still in the decoder.
struct ShownPicture {
    slot: DpbSlot,
    visible: VisibleRect,
    hdr: HdrMetadata,
    film_grain: Option<Box<FilmGrain>>,
}

impl GpuFrameSampler {
    /// Opens `stream` (an ffprobe index) of `path`, which `probe`
    /// describes; HDR is tone mapped with `tone_mapping`.
    ///
    /// # Errors
    /// The file cannot be demuxed natively, or the GPU does not decode
    /// the stream (`GpuTranscode::check_source`).
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        stream: usize,
        tone_mapping: ToneMapAlgorithm,
    ) -> Result<Self, RemuxError> {
        let info = probe
            .streams
            .get(stream)
            .ok_or_else(|| RemuxError::read(format!("stream {stream}")))?;
        let codec = info.codec_name.clone().unwrap_or_default();
        let video = foxden_probe::media_stream(info, &probe.format, ProbedItem::Video)
            .ok_or_else(|| RemuxError::UnsupportedCodec(codec.clone()))?;
        GpuTranscode::check_source(&video).map_err(RemuxError::Gpu)?;
        let mut demuxer = SourceDemuxer::open(path)?;
        let demuxed = demuxer
            .streams()
            .iter()
            .find(|demuxed| demuxed.index == stream)
            .ok_or(RemuxError::NoStreams)?
            .clone();
        demuxer.select_streams(&[stream]);
        let config = if demuxer.is_matroska() {
            demuxed.codec_private.clone()
        } else {
            remux_track::entry_config(&demuxed.codec_private)
        };
        let framing = SampleFraming::try_new(&codec, &config)?;
        Ok(Self {
            demuxer,
            stream,
            codec,
            framing,
            time_base: demuxed.time_base,
            source_colour: gpu_encode_settings::video_colour(ColourCodes::from_stream(info)),
            tone_mapping,
        })
    }

    /// The picture at each of `points`, at every one of `sizes`, handed
    /// to `on_point` in point order as they are made. A point
    /// whose packets cannot be found is skipped.
    ///
    /// # Errors
    /// Reading, decoding or rendering fails.
    pub fn sample(
        &mut self,
        device: &VideoDevice,
        points: &[SamplePoint],
        sizes: &[ThumbnailSize],
        mut on_point: impl FnMut(SampledPoint),
    ) -> Result<(), RemuxError> {
        let stage = PlaceboStage::new(device).map_err(gpu_transcode::gpu_error)?;
        stage.set_tone_mapping(self.tone_mapping);
        let mut targets: Vec<ScaledFrame<'_>> = Vec::with_capacity(sizes.len());
        for size in sizes {
            targets.push(
                stage
                    .new_frame(size.width, size.height)
                    .map_err(gpu_transcode::gpu_error)?,
            );
        }
        let mut decoder: Option<SourceDecoder<'_>> = None;
        for (position, point) in points.iter().enumerate() {
            let packets = self.packets(point)?;
            if packets.is_empty() {
                continue;
            }
            let Some((shown, decoded)) = self.decode(device, decoder.take(), &packets, point)?
            else {
                continue;
            };
            let frames = self.render(&stage, &decoded, &shown, &mut targets)?;
            decoder = Some(decoded);
            on_point(SampledPoint { position, frames });
        }
        Ok(())
    }

    /// The packets `point` needs, in file order: its keyframe, and when
    /// the point is later, those up to it and a few past.
    fn packets(&mut self, point: &SamplePoint) -> Result<Vec<Packet>, RemuxError> {
        self.demuxer
            .seek(self.stream, self.time_of_ticks(point.keyframe))?;
        let mut packets: Vec<Packet> = Vec::new();
        let mut past = 0;
        while let Some(packet) = self.demuxer.next_packet()? {
            if packet.stream_index != self.stream {
                continue;
            }
            let ticks = packet.pts.map(|pts| self.ticks(pts));
            if packets.is_empty() {
                // Up to the keyframe (the seek lands before it).
                if !packet.keyframe || ticks.is_some_and(|ticks| ticks < point.keyframe) {
                    continue;
                }
                let alone =
                    point.keyframe_only() || ticks.is_some_and(|ticks| ticks >= point.shown_at);
                packets.push(packet);
                if alone {
                    break;
                }
                continue;
            }
            if packet.keyframe {
                break;
            }
            if ticks.is_some_and(|ticks| ticks >= point.shown_at) {
                past += 1;
            }
            packets.push(packet);
            if past > REORDER_PACKETS {
                break;
            }
        }
        Ok(packets)
    }

    /// Decodes `packets` and returns the picture shown at or after the
    /// point (else the last shown), with the decoder that holds it.
    fn decode<'device>(
        &self,
        device: &'device VideoDevice,
        mut decoder: Option<SourceDecoder<'device>>,
        packets: &[Packet],
        point: &SamplePoint,
    ) -> Result<Option<(ShownPicture, SourceDecoder<'device>)>, RemuxError> {
        let mut stream = SourceStream::from_codec(&self.codec)
            .ok_or_else(|| RemuxError::UnsupportedCodec(self.codec.clone()))?;
        for (position, packet) in packets.iter().enumerate() {
            let data = self.framing.convert(packet)?;
            let timestamp = u64::try_from(position).expect("a position fits 64 bits");
            stream.push(timestamp, &data).map_err(decode_error)?;
        }
        stream.finish().map_err(decode_error)?;
        let stream_slots = stream.slot_count().unwrap_or(1);
        let mut visible: Option<VisibleRect> = None;
        let mut hdr = HdrMetadata::default();
        let mut shown: Option<ShownPicture> = None;
        while let Some(event) = stream.next_event() {
            match event {
                SourceEvent::Decode(picture) => {
                    let slot_count = picture.slot_count().unwrap_or(stream_slots);
                    let current =
                        SourceDecoder::for_picture(decoder.take(), device, &picture, slot_count)
                            .map_err(gpu_transcode::gpu_error)?;
                    let current = decoder.insert(current);
                    visible = Some(picture.visible_rect());
                    hdr = picture.hdr();
                    current.decode(&picture).map_err(gpu_transcode::gpu_error)?;
                }
                SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain,
                } => {
                    let pts = usize::try_from(timestamp)
                        .ok()
                        .and_then(|position| packets.get(position))
                        .and_then(|packet| packet.pts);
                    shown = Some(ShownPicture {
                        slot,
                        visible: visible.expect("pictures are output after their decode"),
                        hdr,
                        film_grain,
                    });
                    let reached = pts.is_some_and(|pts| self.ticks(pts) >= point.shown_at);
                    if point.keyframe_only() || reached {
                        break;
                    }
                }
            }
        }
        Ok(shown.zip(decoder))
    }

    /// `shown` scaled to each target and read back as RGB.
    fn render(
        &self,
        stage: &PlaceboStage<'_>,
        decoder: &SourceDecoder<'_>,
        shown: &ShownPicture,
        targets: &mut [ScaledFrame<'_>],
    ) -> Result<Vec<RgbFrame>, RemuxError> {
        let image = decoder
            .output_image(shown.slot)
            .map_err(gpu_transcode::gpu_error)?;
        let picture = SourcePicture {
            image: &image,
            visible: shown.visible,
            colour: PictureColour {
                description: self.source_colour,
                hdr: shown.hdr,
            },
            film_grain: shown.film_grain.as_deref(),
        };
        let mut frames = Vec::with_capacity(targets.len());
        for target in targets.iter_mut() {
            stage
                .render(&picture, target, THUMBNAIL_COLOUR, &[])
                .map_err(gpu_transcode::gpu_error)?;
            let nv12 = target.read().map_err(gpu_transcode::gpu_error)?;
            frames.push(full_range_rgb(&nv12));
        }
        Ok(frames)
    }

    /// A time in the stream's time base as ticks (truncated, as
    /// keyframes are stored).
    fn ticks(&self, time: i64) -> i64 {
        let scaled =
            i128::from(time) * i128::from(self.time_base.num) * i128::from(ticks::PER_SECOND)
                / i128::from(self.time_base.den.max(1));
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }

    /// Ticks in the stream's time base.
    fn time_of_ticks(&self, ticks: i64) -> i64 {
        let scaled = i128::from(ticks) * i128::from(self.time_base.den)
            / (i128::from(self.time_base.num.max(1)) * i128::from(ticks::PER_SECOND));
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }
}

/// A stream state's error as a remux error.
#[expect(clippy::needless_pass_by_value, reason = "used with map_err")]
fn decode_error(error: DecodeError) -> RemuxError {
    RemuxError::Gpu(error.to_string())
}

/// Full-range BT.709 NV12 as RGB (Kr 0.2126, Kb 0.0722), in 16.16
/// fixed point.
fn full_range_rgb(frame: &Nv12Frame) -> RgbFrame {
    const RED_CR: i32 = 103_206; // 2 * (1 - Kr)
    const GREEN_CB: i32 = 12_276; // 2 * Kb * (1 - Kb) / Kg
    const GREEN_CR: i32 = 30_679; // 2 * Kr * (1 - Kr) / Kg
    const BLUE_CB: i32 = 121_609; // 2 * (1 - Kb)
    let width = frame.width as usize;
    let height = frame.height as usize;
    let mut pixels = Vec::with_capacity(width * height * 3);
    let clamp = |value: i32| u8::try_from(value.clamp(0, 255)).expect("clamped");
    for row in 0..height {
        let chroma_row = &frame.chroma[row / 2 * width..];
        for column in 0..width {
            let luma = i32::from(frame.luma[row * width + column]) << 16;
            let pair = column / 2 * 2;
            let cb = i32::from(chroma_row[pair]) - 128;
            let cr = i32::from(chroma_row[pair + 1]) - 128;
            let round = 1 << 15;
            pixels.push(clamp((luma + RED_CR * cr + round) >> 16));
            pixels.push(clamp((luma - GREEN_CB * cb - GREEN_CR * cr + round) >> 16));
            pixels.push(clamp((luma + BLUE_CB * cb + round) >> 16));
        }
    }
    RgbFrame {
        width: frame.width,
        height: frame.height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_white_and_red_convert() {
        // 2x2: one chroma pair. Full-range BT.709 red is Y 54, Cb 99,
        // Cr 255.
        let frame = |luma: u8, cb: u8, cr: u8| Nv12Frame {
            width: 2,
            height: 2,
            luma: vec![luma; 4],
            chroma: vec![cb, cr],
        };
        assert_eq!(
            full_range_rgb(&frame(128, 128, 128)).pixels[..3],
            [128, 128, 128]
        );
        assert_eq!(
            full_range_rgb(&frame(255, 128, 128)).pixels[..3],
            [255, 255, 255]
        );
        let red = full_range_rgb(&frame(54, 99, 255)).pixels;
        assert!(red[0] >= 250 && red[1] <= 3 && red[2] <= 3, "{red:?}");
    }
}
