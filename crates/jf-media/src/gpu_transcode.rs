//! `GpuTranscode`: HLS segments of a job whose H.264 video is decoded,
//! scaled and encoded again on the GPU (jf-gpu), its audio copied as the
//! remuxer copies it.

use std::path::Path;

use jf_gpu::EncodedFrame;
use jf_gpu::GpuError;
use jf_gpu::H264Decoder;
use jf_gpu::H264EncodeSettings;
use jf_gpu::H264Encoder;
use jf_gpu::PictureKind;
use jf_gpu::PlaceboStage;
use jf_gpu::ScaledFrame;
use jf_gpu::VideoColour;
use jf_gpu::VideoDevice;
use jf_gpu::VisibleRect;
use jf_gpu::h264::DpbSlot;
use jf_gpu::h264::H264Picture;
use jf_gpu::h264::H264Stream;
use jf_gpu::h264::StreamEvent;
use jf_probe::Packet;
use jf_probe::ProbeResult;

use crate::annex_b::AnnexB;
use crate::colour_codes::ColourCodes;
use crate::encoded_h264;
use crate::encoding_job::EncodingJob;
use crate::gpu_encode_settings;
use crate::init_segment::InitSegment;
use crate::init_segment::TrackKind;
use crate::job_streams::JobStreams;
use crate::media_segment::MediaSegment;
use crate::remux_error::RemuxError;
use crate::remux_source;
use crate::remux_source::RemuxSource;
use crate::remux_track::RemuxTrack;
use crate::segment_plan::SegmentPlan;
use crate::segment_window;
use crate::segment_window::SegmentWindow;
use crate::segment_window::TimedSample;
use crate::segment_window::VideoCut;
use crate::track_timing::TrackTiming;
use crate::ts_packager::TsPackager;
use crate::video_sample_entry::DolbyVisionSignal;
use crate::video_sample_entry::VideoSampleEntry;

/// A source opened to transcode its first stream (H.264 video) and copy
/// the others.
#[derive(Debug)]
pub struct GpuTranscode {
    source: RemuxSource,
    /// The source's video track (as read).
    input: RemuxTrack,
    /// The tracks as written: the encoded video first.
    tracks: Vec<RemuxTrack>,
    settings: H264EncodeSettings,
    colour: VideoColour,
}

impl GpuTranscode {
    /// Whether the GPU path takes `job`: H.264 video transcoded to H.264
    /// in a container demuxed natively, its audio copied or absent.
    ///
    /// # Errors
    /// Why it does not.
    pub fn check(job: &EncodingJob) -> Result<(), String> {
        let Some(video) = &job.video_stream else {
            return Err("there is no video to transcode".to_owned());
        };
        let codec = video.codec.as_deref().unwrap_or_default();
        if !codec.eq_ignore_ascii_case("h264") {
            return Err(format!("{codec} video is not decoded on the GPU yet"));
        }
        if job.copies_video() {
            return Err("the video is copied".to_owned());
        }
        let output = job.output_video_codec.as_deref().unwrap_or_default();
        if !output.eq_ignore_ascii_case("h264") {
            return Err(format!("{output} video is not encoded on the GPU yet"));
        }
        let pixel_format = video.video.pixel_format.as_deref().unwrap_or_default();
        if !matches!(pixel_format, "yuv420p" | "yuvj420p") {
            return Err(format!(
                "{pixel_format} video is not decoded on the GPU yet (8-bit 4:2:0 only)"
            ));
        }
        if video.video.is_interlaced {
            return Err("interlaced video is not decoded on the GPU yet".to_owned());
        }
        if let Some(audio) = &job.audio_stream
            && !job.copies_audio()
        {
            let codec = audio.codec.as_deref().unwrap_or_default();
            return Err(format!("the {codec} audio is transcoded"));
        }
        // The rest as the remuxer packages copies: container and codecs.
        RemuxSource::check_packaging(job)
    }

    /// Opens the source of `job` (`check` it first) with the encode its
    /// output asks for; `device` writes the parameter sets.
    ///
    /// # Errors
    /// The source cannot be read or packaged, or the GPU does not take
    /// the encode.
    pub fn open_job(job: &EncodingJob, device: &VideoDevice) -> Result<Self, RemuxError> {
        let source = JobStreams::from_job(job)?;
        let video = source
            .probe
            .streams
            .get(source.streams[0])
            .ok_or(RemuxError::NoStreams)?;
        let frame_rate = video
            .r_frame_rate
            .as_deref()
            .and_then(gpu_encode_settings::frame_rate)
            .ok_or_else(|| RemuxError::Gpu("the video has no frame rate".to_owned()))?;
        let colour = gpu_encode_settings::video_colour(ColourCodes::from_stream(video));
        let settings =
            gpu_encode_settings::h264_settings(job, frame_rate, colour).map_err(RemuxError::Gpu)?;
        Self::open(
            &source.path,
            &source.probe,
            &source.streams,
            settings,
            device,
        )
    }

    /// Opens `path` to transcode `streams[0]` (H.264 video) as `settings`
    /// say and copy the rest, as tracks 1, 2, ….
    ///
    /// # Errors
    /// The file cannot be read, a stream cannot be packaged, or the GPU
    /// does not take the encode.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        streams: &[usize],
        settings: H264EncodeSettings,
        device: &VideoDevice,
    ) -> Result<Self, RemuxError> {
        let source = RemuxSource::open(path, probe, streams, DolbyVisionSignal::Drop)?;
        let input = source.tracks()[0].clone();
        if !input.is_video() || input.codec != "h264" {
            return Err(RemuxError::UnsupportedCodec(input.codec));
        }
        let encoder = H264Encoder::new(device, &settings).map_err(gpu_error)?;
        let config = encoded_h264::avc_config(encoder.header())
            .ok_or_else(|| RemuxError::Gpu("the encoder wrote no parameter sets".to_owned()))?;
        let colour = settings.colour;
        let entry = VideoSampleEntry {
            fourcc: *b"avc1",
            width: u16::try_from(settings.width).unwrap_or(u16::MAX),
            height: u16::try_from(settings.height).unwrap_or(u16::MAX),
            config_kind: *b"avcC",
            config: config.clone(),
            field: None,
            colour: None,
            dolby_vision: None,
            pixel_aspect: None,
            compressor: Vec::new(),
        };
        let mut output = input.clone();
        output.track.kind = TrackKind::Video {
            width: settings.width,
            height: settings.height,
        };
        output.track.sample_entry = entry.to_bytes();
        // No B-frames: decode times are presentation times.
        output.track.edit_media_time = None;
        output.timing = TrackTiming {
            shift: 0,
            reorder_depth: 0,
            frame_duration: input.timing.frame_duration,
            guess_decode_times: false,
        };
        output.codec_config = config;
        let mut tracks = source.tracks().to_vec();
        tracks[0] = output;
        Ok(Self {
            source,
            input,
            tracks,
            settings,
            colour,
        })
    }

    /// The tracks as written, the encoded video first.
    #[must_use]
    pub fn tracks(&self) -> &[RemuxTrack] {
        &self.tracks
    }

    /// The fMP4 initialisation segment.
    #[must_use]
    pub fn init_segment(&self) -> Vec<u8> {
        InitSegment {
            tracks: self
                .tracks
                .iter()
                .map(|track| track.track.clone())
                .collect(),
        }
        .to_bytes()
    }

    /// fMP4 media segment `index` of `plan` (equal lengths): the video
    /// pictures shown inside it, encoded from a keyframe, and the audio
    /// as the remuxer cuts it.
    ///
    /// # Errors
    /// Reading the source fails, or the GPU does.
    pub fn media_segment(
        &mut self,
        device: &VideoDevice,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<u8>, RemuxError> {
        let samples = self.segment_samples(device, plan, index)?;
        let mut fragments = Vec::new();
        for (track, samples) in self.tracks.iter().zip(samples) {
            if !samples.is_empty() {
                fragments.push(remux_source::fragment(track, samples));
            }
        }
        Ok(MediaSegment {
            sequence_number: u32::try_from(index + 1).unwrap_or(u32::MAX),
            fragments,
        }
        .to_bytes())
    }

    /// MPEG-TS segment `index` of `plan`, as `media_segment`.
    ///
    /// # Errors
    /// As `media_segment`, or a codec MPEG-TS does not carry.
    pub fn ts_segment(
        &mut self,
        device: &VideoDevice,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<u8>, RemuxError> {
        let packager = TsPackager::new(&self.tracks)?;
        let samples = self.segment_samples(device, plan, index)?;
        packager.segment(samples, index)
    }

    /// Each written track's samples in segment `index` of `plan`.
    fn segment_samples(
        &mut self,
        device: &VideoDevice,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<Vec<TimedSample>>, RemuxError> {
        let window = SegmentWindow::of(plan, index)?;
        let mut collected = self.source.read_packets(window, VideoCut::Decode)?;
        let mut samples = Vec::with_capacity(collected.len());
        let video = collected.remove(0);
        let rest: Vec<Vec<TimedSample>> = collected
            .into_iter()
            .zip(&self.tracks[1..])
            .map(|(collected, track)| segment_window::timed_samples(track, collected))
            .collect();
        let encoding = Encoding {
            input: &self.input,
            settings: &self.settings,
            colour: self.colour,
            window,
        };
        samples.push(encoding.run(device, video.packets())?);
        samples.extend(rest);
        Ok(samples)
    }
}

/// One segment's video encode.
struct Encoding<'job> {
    input: &'job RemuxTrack,
    settings: &'job H264EncodeSettings,
    colour: VideoColour,
    window: SegmentWindow,
}

/// The GPU objects of one encode.
struct Pipeline<'stage, 'device> {
    stage: &'stage PlaceboStage<'device>,
    encoder: H264Encoder<'device>,
    /// Made for the first picture, and again when the sequence changes.
    decoder: Option<H264Decoder<'device>>,
    frame: ScaledFrame<'stage>,
}

impl Pipeline<'_, '_> {
    /// Renders the picture decoded into `slot` for the encoder and
    /// encodes it as `kind` allows.
    fn encode(
        &mut self,
        slot: DpbSlot,
        visible: VisibleRect,
        colour: VideoColour,
        kind: PictureKind,
    ) -> Result<EncodedFrame, RemuxError> {
        let decoder = self
            .decoder
            .as_ref()
            .expect("pictures are output after their decode");
        let image = decoder.output_image(slot).map_err(gpu_error)?;
        self.stage
            .render(&image, visible, colour, &mut self.frame, colour)
            .map_err(gpu_error)?;
        self.encoder
            .encode(&mut self.frame, kind)
            .map_err(gpu_error)
    }
}

impl Encoding<'_> {
    /// Decodes `packets` (from a keyframe, in decode order) and encodes
    /// the pictures shown inside the window, the first as a keyframe.
    fn run(
        &self,
        device: &VideoDevice,
        packets: &[Packet],
    ) -> Result<Vec<TimedSample>, RemuxError> {
        let stream = self.parse(packets)?;
        let stage = PlaceboStage::new(device).map_err(gpu_error)?;
        let encoder = H264Encoder::new(device, self.settings).map_err(gpu_error)?;
        let frame = stage.new_encoder_frame(&encoder).map_err(gpu_error)?;
        let mut pipeline = Pipeline {
            stage: &stage,
            encoder,
            decoder: None,
            frame,
        };
        self.encode_all(device, stream, &mut pipeline, packets)
    }

    /// The packets as one H.264 stream, each picture's timestamp its
    /// packet's position.
    fn parse(&self, packets: &[Packet]) -> Result<H264Stream, RemuxError> {
        let annex_b = AnnexB::from_avcc(&self.input.codec_config)
            .ok_or_else(|| RemuxError::MissingConfig("h264".to_owned()))?;
        let mut stream = H264Stream::new();
        for (position, packet) in packets.iter().enumerate() {
            let data = annex_b
                .convert(&packet.data, packet.keyframe)
                .ok_or_else(|| RemuxError::read("an H.264 sample's NAL unit lengths"))?;
            let timestamp = u64::try_from(position).expect("a position fits 64 bits");
            stream
                .push(timestamp, &data)
                .map_err(|error| RemuxError::Gpu(error.to_string()))?;
        }
        stream
            .finish()
            .map_err(|error| RemuxError::Gpu(error.to_string()))?;
        Ok(stream)
    }

    /// Follows `stream`'s events: decodes each picture, and renders and
    /// encodes those shown inside the window.
    fn encode_all<'device>(
        &self,
        device: &'device VideoDevice,
        mut stream: H264Stream,
        pipeline: &mut Pipeline<'_, 'device>,
        packets: &[Packet],
    ) -> Result<Vec<TimedSample>, RemuxError> {
        let slot_count = stream.slot_count().unwrap_or(1);
        let mut visible: Option<VisibleRect> = None;
        let mut encoded: Vec<TimedSample> = Vec::new();
        let mut next_pts: Option<i64> = None;
        while let Some(event) = stream.next_event() {
            match event {
                StreamEvent::Decode(picture) => {
                    let decoder = match pipeline.decoder.take() {
                        Some(decoder) if decoder.fits(&picture, slot_count) => decoder,
                        _ => H264Decoder::new(device, &picture, slot_count).map_err(gpu_error)?,
                    };
                    let decoder = pipeline.decoder.insert(decoder);
                    visible = Some(visible_rect(&picture));
                    decoder.decode(&picture).map_err(gpu_error)?;
                }
                StreamEvent::Output {
                    slot, timestamp, ..
                } => {
                    let packet = usize::try_from(timestamp)
                        .ok()
                        .and_then(|position| packets.get(position))
                        .expect("timestamps are packet positions");
                    let pts = packet.pts.unwrap_or(0);
                    let ticks = self.input.ticks(pts);
                    if self.window.start.is_some_and(|start| ticks < start) {
                        continue;
                    }
                    if self.window.end.is_some_and(|end| ticks >= end) {
                        next_pts = Some(next_pts.map_or(pts, |next| next.min(pts)));
                        continue;
                    }
                    let visible = visible.expect("pictures are output after their decode");
                    let kind = if encoded.is_empty() {
                        PictureKind::Keyframe
                    } else {
                        PictureKind::Any
                    };
                    let picture = pipeline.encode(slot, visible, self.colour, kind)?;
                    encoded.push(TimedSample {
                        pts,
                        dts: pts,
                        duration: 0,
                        keyframe: picture.keyframe,
                        data: encoded_h264::length_prefixed(&picture.data),
                    });
                }
            }
        }
        set_durations(&mut encoded, next_pts, self.input.timing.frame_duration);
        Ok(encoded)
    }
}

/// Each sample lasts until the next; the last until `next_pts` (the
/// first picture after the segment) or one frame.
fn set_durations(samples: &mut [TimedSample], next_pts: Option<i64>, frame_duration: i64) {
    for position in 0..samples.len() {
        let end = samples
            .get(position + 1)
            .map(|next| next.pts)
            .or(next_pts)
            .unwrap_or(samples[position].pts + frame_duration);
        samples[position].duration = end - samples[position].pts;
    }
}

/// The part of `picture` its SPS shows.
fn visible_rect(picture: &H264Picture) -> VisibleRect {
    let rectangle = picture.sps().visible_rectangle();
    VisibleRect {
        left: rectangle.min.x,
        top: rectangle.min.y,
        width: rectangle.max.x - rectangle.min.x,
        height: rectangle.max.y - rectangle.min.y,
    }
}

fn gpu_error(error: GpuError) -> RemuxError {
    RemuxError::Gpu(error.to_string())
}
