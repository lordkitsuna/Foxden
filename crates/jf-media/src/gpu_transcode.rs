//! `GpuTranscode`: HLS segments of a job whose video is decoded,
//! scaled and encoded again on the GPU (jf-gpu), its audio copied as the
//! remuxer copies it.

use std::borrow::Cow;
use std::path::Path;

use jf_gpu::EncodedFrame;
use jf_gpu::FilmGrain;
use jf_gpu::GpuError;
use jf_gpu::HdrMetadata;
use jf_gpu::PictureColour;
use jf_gpu::PictureKind;
use jf_gpu::PlaceboStage;
use jf_gpu::ScaledFrame;
use jf_gpu::SourcePicture;
use jf_gpu::VideoDevice;
use jf_gpu::VisibleRect;
use jf_gpu::h264::DpbSlot;
use jf_probe::Packet;
use jf_probe::ProbeResult;

use crate::annex_b::AnnexB;
use crate::colour_codes::ColourCodes;
use crate::device_profile::VideoRangeType;
use crate::encoding_job::EncodingJob;
use crate::gpu_encode::GpuEncode;
use crate::gpu_encode::GpuOutputCodec;
use crate::gpu_encode_settings;
use crate::gpu_encoder::GpuEncoder;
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
use crate::source_decoder::SourceDecoder;
use crate::source_stream::SourceEvent;
use crate::source_stream::SourceStream;
use crate::track_timing::TrackTiming;
use crate::ts_packager::TsPackager;
use crate::video_encoding_settings::ToneMapping;
use crate::video_range;
use crate::video_sample_entry::DolbyVisionSignal;
use crate::video_sample_entry::VideoSampleEntry;

/// A source opened to transcode its first stream (video) and copy the
/// others.
#[derive(Debug)]
pub struct GpuTranscode {
    source: RemuxSource,
    /// The source's video track (as read).
    input: RemuxTrack,
    /// The tracks as written: the encoded video first.
    tracks: Vec<RemuxTrack>,
    encode: GpuEncode,
}

impl GpuTranscode {
    /// Whether the GPU path takes `job`: H.264 (8-bit), HEVC, AV1 or VP9
    /// (8- or 10-bit 4:2:0; SDR, or PQ and HLG tone mapped, Dolby Vision
    /// through its base layer) video transcoded to H.264 or HEVC in a
    /// container demuxed natively, its audio copied or absent.
    ///
    /// # Errors
    /// Why it does not.
    pub fn check(job: &EncodingJob) -> Result<(), String> {
        let Some(video) = &job.video_stream else {
            return Err("there is no video to transcode".to_owned());
        };
        let codec = video
            .codec
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let pixel_formats: &[&str] = match codec.as_str() {
            "h264" => &["yuv420p", "yuvj420p"],
            "hevc" | "av1" | "vp9" => &["yuv420p", "yuvj420p", "yuv420p10le"],
            _ => return Err(format!("{codec} video is not decoded on the GPU yet")),
        };
        if job.copies_video() {
            return Err("the video is copied".to_owned());
        }
        gpu_encode_settings::output_codec(job)?;
        let pixel_format = video.video.pixel_format.as_deref().unwrap_or_default();
        if !pixel_formats.contains(&pixel_format) {
            return Err(format!(
                "{pixel_format} {codec} video is not decoded on the GPU yet"
            ));
        }
        // Dolby Vision with a compatible base layer (profiles 7, 8) is
        // tone mapped from that layer, as Jellyfin does; profile 5 needs
        // its RPUs' reshaping, whatever its record's flags say.
        let (_, range_type) = video_range::video_color_range(video);
        let profile_5 = video
            .video
            .dolby_vision
            .is_some_and(|config| config.profile == 5);
        if range_type == VideoRangeType::Dovi || profile_5 {
            return Err(
                "Dolby Vision without a compatible base layer is not reshaped on the GPU"
                    .to_owned(),
            );
        }
        if let Some(subtitle) = job
            .burnt_picture_subtitle()
            .or_else(|| job.burnt_text_subtitle())
        {
            let codec = subtitle.codec.as_deref().unwrap_or_default();
            return Err(format!("the {codec} subtitle is burnt in"));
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
    /// output asks for, HDR tone mapped as `tone_mapping` says; `device`
    /// writes the parameter sets.
    ///
    /// # Errors
    /// The source cannot be read or packaged, or the GPU does not take
    /// the encode.
    pub fn open_job(
        job: &EncodingJob,
        device: &VideoDevice,
        tone_mapping: &ToneMapping,
    ) -> Result<Self, RemuxError> {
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
        let encode = gpu_encode_settings::gpu_encode(job, frame_rate, colour, tone_mapping)
            .map_err(RemuxError::Gpu)?;
        Self::open(&source.path, &source.probe, &source.streams, encode, device)
    }

    /// Opens `path` to transcode `streams[0]` (H.264, HEVC, AV1 or VP9 video) as
    /// `encode` says and copy the rest, as tracks 1, 2, ….
    ///
    /// # Errors
    /// The file cannot be read, a stream cannot be packaged, or the GPU
    /// does not take the encode.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        streams: &[usize],
        encode: GpuEncode,
        device: &VideoDevice,
    ) -> Result<Self, RemuxError> {
        let settings = encode.settings;
        let source = RemuxSource::open(path, probe, streams, DolbyVisionSignal::Drop)?;
        let input = source.tracks()[0].clone();
        if !input.is_video() || !matches!(input.codec.as_str(), "h264" | "hevc" | "av1" | "vp9") {
            return Err(RemuxError::UnsupportedCodec(input.codec));
        }
        let encoder = GpuEncoder::new(device, encode.codec, &settings).map_err(gpu_error)?;
        let config = encoder
            .codec_config()
            .ok_or_else(|| RemuxError::Gpu("the encoder wrote no parameter sets".to_owned()))?;
        // `hvc1` as Jellyfin tags HEVC: parameter sets in the record only.
        let (fourcc, config_kind) = match encode.codec {
            GpuOutputCodec::H264 => (*b"avc1", *b"avcC"),
            GpuOutputCodec::Hevc => (*b"hvc1", *b"hvcC"),
            GpuOutputCodec::Av1 => (*b"av01", *b"av1C"),
        };
        let entry = VideoSampleEntry {
            fourcc,
            width: u16::try_from(settings.width).unwrap_or(u16::MAX),
            height: u16::try_from(settings.height).unwrap_or(u16::MAX),
            config_kind,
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
        output.codec = encode.codec.as_str().to_owned();
        output.codec_config = config;
        let mut tracks = source.tracks().to_vec();
        tracks[0] = output;
        Ok(Self {
            source,
            input,
            tracks,
            encode,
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
            encode: &self.encode,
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
    encode: &'job GpuEncode,
    window: SegmentWindow,
}

/// The GPU objects of one encode.
struct Pipeline<'stage, 'device> {
    stage: &'stage PlaceboStage<'device>,
    encoder: GpuEncoder<'device>,
    /// Made for the first picture, and again when the sequence changes.
    decoder: Option<SourceDecoder<'device>>,
    frame: ScaledFrame<'stage>,
}

impl Pipeline<'_, '_> {
    /// Renders the picture decoded into `slot` (in `gpu_encode`'s source
    /// colours, with `hdr`) with `film_grain` added, for the encoder,
    /// and encodes it as `kind` allows.
    fn encode(
        &mut self,
        slot: DpbSlot,
        visible: VisibleRect,
        hdr: HdrMetadata,
        film_grain: Option<&FilmGrain>,
        gpu_encode: &GpuEncode,
        kind: PictureKind,
    ) -> Result<EncodedFrame, RemuxError> {
        let colour = PictureColour {
            description: gpu_encode.source_colour,
            hdr,
        };
        let decoder = self
            .decoder
            .as_ref()
            .expect("pictures are output after their decode");
        let image = decoder.output_image(slot).map_err(gpu_error)?;
        self.stage
            .render(
                &SourcePicture {
                    image: &image,
                    visible,
                    colour,
                    film_grain,
                },
                &mut self.frame,
                gpu_encode.settings.colour,
                &[],
            )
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
        stage.set_tone_mapping(self.encode.tone_mapping);
        let encoder =
            GpuEncoder::new(device, self.encode.codec, &self.encode.settings).map_err(gpu_error)?;
        let frame = encoder.new_frame(&stage).map_err(gpu_error)?;
        let mut pipeline = Pipeline {
            stage: &stage,
            encoder,
            decoder: None,
            frame,
        };
        self.encode_all(device, stream, &mut pipeline, packets)
    }

    /// The packets as one stream of the source's codec, each picture's
    /// timestamp its packet's position.
    fn parse(&self, packets: &[Packet]) -> Result<SourceStream, RemuxError> {
        let codec = self.input.codec.as_str();
        let framing = SampleFraming::try_new(codec, &self.input.codec_config)?;
        let mut stream = SourceStream::from_codec(codec)
            .ok_or_else(|| RemuxError::UnsupportedCodec(codec.to_owned()))?;
        for (position, packet) in packets.iter().enumerate() {
            let data = framing.convert(packet)?;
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
        mut stream: SourceStream,
        pipeline: &mut Pipeline<'_, 'device>,
        packets: &[Packet],
    ) -> Result<Vec<TimedSample>, RemuxError> {
        let slot_count = stream.slot_count().unwrap_or(1);
        let mut visible: Option<VisibleRect> = None;
        let mut hdr = HdrMetadata::default();
        let mut encoded: Vec<TimedSample> = Vec::new();
        let mut next_pts: Option<i64> = None;
        while let Some(event) = stream.next_event() {
            match event {
                SourceEvent::Decode(picture) => {
                    let previous = pipeline.decoder.take();
                    let decoder =
                        SourceDecoder::for_picture(previous, device, &picture, slot_count)
                            .map_err(gpu_error)?;
                    let decoder = pipeline.decoder.insert(decoder);
                    visible = Some(picture.visible_rect());
                    hdr = picture.hdr();
                    decoder.decode(&picture).map_err(gpu_error)?;
                }
                SourceEvent::Output {
                    slot,
                    timestamp,
                    film_grain,
                } => {
                    let pts = packet_pts(packets, timestamp);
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
                    let picture = pipeline.encode(
                        slot,
                        visible,
                        hdr,
                        film_grain.as_deref(),
                        self.encode,
                        kind,
                    )?;
                    encoded.push(TimedSample {
                        pts,
                        dts: pts,
                        duration: 0,
                        keyframe: picture.keyframe,
                        data: pipeline.encoder.sample(&picture),
                    });
                }
            }
        }
        set_durations(&mut encoded, next_pts, self.input.timing.frame_duration);
        Ok(encoded)
    }
}

/// `av1C`'s first byte: its marker bit and version 1.
const AV1_CONFIG_MARKER: u8 = 0x81;

/// How a container sample becomes the stream state's input.
enum SampleFraming {
    /// Length-prefixed NAL units (H.264, HEVC) to Annex B.
    AnnexB(AnnexB),
    /// AV1's OBUs as stored, a key frame's sample led by the
    /// configuration's OBUs (its sequence header), which a sample may
    /// leave out.
    Av1 { config_obus: Vec<u8> },
    /// VP9 frames and superframes as stored.
    Vp9,
}

impl SampleFraming {
    fn try_new(codec: &str, config: &[u8]) -> Result<Self, RemuxError> {
        let missing = || RemuxError::MissingConfig(codec.to_owned());
        Ok(match codec {
            "h264" => Self::AnnexB(AnnexB::from_avcc(config).ok_or_else(missing)?),
            "hevc" => Self::AnnexB(AnnexB::from_hvcc(config).ok_or_else(missing)?),
            // `av1C`: four bytes, then the configuration OBUs.
            "av1" if config.first() == Some(&AV1_CONFIG_MARKER) => Self::Av1 {
                config_obus: config.get(4..).ok_or_else(missing)?.to_vec(),
            },
            "av1" => return Err(missing()),
            "vp9" => Self::Vp9,
            _ => return Err(RemuxError::UnsupportedCodec(codec.to_owned())),
        })
    }

    fn convert<'packet>(&self, packet: &'packet Packet) -> Result<Cow<'packet, [u8]>, RemuxError> {
        match self {
            Self::AnnexB(annex_b) => annex_b
                .convert(&packet.data, packet.keyframe)
                .map(Cow::Owned)
                .ok_or_else(|| RemuxError::read("a sample's NAL unit lengths")),
            Self::Av1 { config_obus } if packet.keyframe && !config_obus.is_empty() => {
                Ok(Cow::Owned([config_obus.as_slice(), &packet.data].concat()))
            }
            Self::Av1 { .. } | Self::Vp9 => Ok(Cow::Borrowed(&packet.data)),
        }
    }
}

/// The presentation time of the packet at position `timestamp`.
fn packet_pts(packets: &[Packet], timestamp: u64) -> i64 {
    let packet = usize::try_from(timestamp)
        .ok()
        .and_then(|position| packets.get(position))
        .expect("timestamps are packet positions");
    packet.pts.unwrap_or(0)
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

fn gpu_error(error: GpuError) -> RemuxError {
    RemuxError::Gpu(error.to_string())
}
