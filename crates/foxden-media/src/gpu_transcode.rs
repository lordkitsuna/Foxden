//! `GpuTranscode`: HLS segments of a job whose video is decoded,
//! scaled and encoded again on the GPU (foxden-gpu), its audio copied as the
//! remuxer copies it.

use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use foxden_ass::RasterFrame;
use foxden_core::MediaStream;
use foxden_core::ticks;
use foxden_gpu::EncodeSettings;
use foxden_gpu::EncodedFrame;
use foxden_gpu::FilmGrain;
use foxden_gpu::GpuError;
use foxden_gpu::HdrMetadata;
use foxden_gpu::Overlay;
use foxden_gpu::OverlayImage;
use foxden_gpu::PictureColour;
use foxden_gpu::PictureKind;
use foxden_gpu::PlaceboStage;
use foxden_gpu::ScaledFrame;
use foxden_gpu::SourcePicture;
use foxden_gpu::VideoDevice;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::DpbSlot;
use foxden_probe::Packet;
use foxden_probe::ProbeResult;

use crate::annex_b::AnnexB;
use crate::audio_arguments::AudioEncodingSettings;
use crate::audio_segments::AudioPlan;
use crate::burnt_subtitles;
use crate::burnt_subtitles::BurntSubtitles;
use crate::burnt_subtitles::LoadedBurnIn;
use crate::burnt_subtitles::PictureSubtitles;
use crate::burnt_subtitles::SubtitleBurnIn;
use crate::colour_codes::ColourCodes;
use crate::device_profile::VideoRangeType;
use crate::encoding_job::EncodingJob;
use crate::file_position;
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
use crate::segment_window::SideStream;
use crate::segment_window::TimedSample;
use crate::segment_window::VideoCut;
use crate::source_decoder::SourceDecoder;
use crate::source_stream::SourceEvent;
use crate::source_stream::SourceStream;
use crate::subtitle_scaling::OverlayRect;
use crate::subtitle_scaling::SubtitleScaling;
use crate::subtitles::burn_in_script::BurnInScript;
use crate::subtitles::subtitle_picture::SubtitlePicture;
use crate::subtitles::subtitle_timeline::PictureSubtitleCodec;
use crate::track_timing::TrackTiming;
use crate::ts_packager::TsPackager;
use crate::video_encoding_settings::ToneMapping;
use crate::video_range;
use crate::video_sample_entry::DolbyVisionSignal;
use crate::video_sample_entry::VideoSampleEntry;

/// ffmpeg's `AV_TIME_BASE`.
const MICROSECONDS_PER_SECOND: i64 = 1_000_000;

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
    subtitles: Option<BurntSubtitles>,
    quality: QualityLevel,
}

/// What opening a job's transcode reads and makes once, kept so that
/// more transcodes of the job (a playback's lanes, ADR 0078) open
/// without doing it again: the source probed, the encode, the subtitle
/// with its fonts loaded, and the parameter sets the init segment
/// holds. Cheap to clone (the probe and the font data are shared).
#[derive(Debug, Clone)]
pub struct TranscodeParts {
    path: PathBuf,
    probe: Arc<ProbeResult>,
    streams: Vec<usize>,
    encode: GpuEncode,
    burn_in: Option<LoadedBurnIn>,
    audio: Option<AudioPlan>,
    /// The video's codec configuration record, as the init segment
    /// holds it: every segment's encoder must write the same.
    config: Vec<u8>,
    /// The encode quality levels the device offers.
    levels: u32,
    /// Shared by the job's transcodes (`QualityLevel::held_back`).
    held_back: Arc<AtomicBool>,
}

impl TranscodeParts {
    /// The parts of `job`'s transcode (`check` it first): its source
    /// probed, the encode its output asks for (HDR tone mapped as
    /// `tone_mapping` says), its subtitle's fonts loaded, and an
    /// encoder made on `device` for the parameter sets. Blocking.
    ///
    /// # Errors
    /// The source cannot be read, or the GPU does not take the encode.
    pub fn for_job(
        job: &EncodingJob,
        device: &VideoDevice,
        tone_mapping: &ToneMapping,
        audio_settings: &AudioEncodingSettings,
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
        let burn_in = match (job.burnt_picture_subtitle(), &job.video_stream) {
            (Some(subtitle), Some(video)) => {
                let streams = &job.media_source.streams;
                let stream = file_position::file_position(streams, subtitle.index)
                    .ok_or_else(|| RemuxError::read(format!("stream index {}", subtitle.index)))?;
                let scaling = SubtitleScaling::for_job(job, video, subtitle)
                    .ok_or_else(|| RemuxError::Gpu("no subtitle scaling".to_owned()))?;
                Some(SubtitleBurnIn::Picture { stream, scaling })
            }
            _ => text_burn_in(job)?,
        };
        let audio = AudioPlan::for_job(job, audio_settings);
        Self::new(
            source.path,
            Arc::new(source.probe),
            source.streams,
            Transcoding {
                encode,
                burn_in,
                audio: audio.as_ref(),
            },
            device,
        )
    }

    /// The parts of transcoding `streams` of `path` as `transcoding`
    /// says, an encoder made on `device` for the parameter sets.
    fn new(
        path: PathBuf,
        probe: Arc<ProbeResult>,
        streams: Vec<usize>,
        transcoding: Transcoding<'_>,
        device: &VideoDevice,
    ) -> Result<Self, RemuxError> {
        let Transcoding {
            encode,
            burn_in,
            audio,
        } = transcoding;
        let encoder = GpuEncoder::new(device, encode.codec, &encode.settings).map_err(gpu_error)?;
        let config = encoder
            .codec_config()
            .ok_or_else(|| RemuxError::Gpu("the encoder wrote no parameter sets".to_owned()))?;
        let levels = encoder.quality_levels();
        Ok(Self {
            path,
            probe,
            streams,
            encode,
            burn_in: burn_in.map(LoadedBurnIn::load),
            audio: audio.cloned(),
            config,
            levels,
            held_back: Arc::default(),
        })
    }
}

/// The encode quality level of the next segments.
#[derive(Debug)]
struct QualityLevel {
    /// The init segment's level: the encode's own.
    default: u32,
    /// The level asked for (`set_alone`), below `levels`.
    wanted: u32,
    /// The levels the device offers.
    levels: u32,
    /// Set once an encoder at `wanted` could not be made or wrote other
    /// parameter sets than the init segment holds: the job's segments
    /// stay at `default` from then on. Shared by its transcodes, so that
    /// a playback's lanes find this out (and warn) once.
    held_back: Arc<AtomicBool>,
}

impl QualityLevel {
    /// The level the next segment is made at.
    fn level(&self) -> u32 {
        if self.held_back.load(Ordering::Relaxed) {
            self.default
        } else {
            self.wanted
        }
    }

    /// The segment's encoder, made by `make` at the level wanted; at the
    /// default level instead when that fails or `record` (its parameter
    /// sets) differs from `config`, the init segment's (samples carry
    /// none of their own), holding the job back there.
    ///
    /// # Errors
    /// The encoder at the default level cannot be made, or writes other
    /// parameter sets than `config` (another device after a loss).
    fn encoder<E>(
        &self,
        config: &[u8],
        mut make: impl FnMut(u32) -> Result<E, RemuxError>,
        record: impl Fn(&E) -> Option<Vec<u8>>,
    ) -> Result<E, RemuxError> {
        let level = self.level();
        if level != self.default {
            let reason = match make(level) {
                Ok(encoder) if record(&encoder).as_deref() == Some(config) => return Ok(encoder),
                Ok(_) => "it writes other parameter sets".to_owned(),
                Err(error) => error.to_string(),
            };
            if !self.held_back.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    level,
                    %reason,
                    "the GPU encoder cannot be used at this quality level; \
                     the playback stays at the default"
                );
            }
        }
        let encoder = make(self.default)?;
        if record(&encoder).as_deref() != Some(config) {
            return Err(RemuxError::Gpu(
                "the encoder writes other parameter sets than the init segment holds".to_owned(),
            ));
        }
        Ok(encoder)
    }
}

impl GpuTranscode {
    /// Whether the GPU path takes `job`: H.264 (8-bit), HEVC, AV1 or VP9
    /// (8- or 10-bit 4:2:0; SDR, or PQ and HLG tone mapped, Dolby Vision
    /// through its base layer) video transcoded to H.264, HEVC or AV1 in a
    /// container demuxed natively, its audio copied or absent, an
    /// embedded PGS or VobSub subtitle or a text subtitle burnt in.
    ///
    /// # Errors
    /// Why it does not.
    pub fn check(job: &EncodingJob) -> Result<(), String> {
        let Some(video) = &job.video_stream else {
            return Err("there is no video to transcode".to_owned());
        };
        Self::check_source(video)?;
        if job.copies_video() {
            return Err("the video is copied".to_owned());
        }
        gpu_encode_settings::output_codec(job)?;
        if let Some(subtitle) = job.burnt_text_subtitle() {
            burnt_subtitles::check_text(subtitle)?;
        }
        if let Some(subtitle) = job.burnt_picture_subtitle() {
            check_burn_in(job, video, subtitle)?;
        }
        // The rest as the remuxer packages: container and codecs, the
        // audio copied or encoded natively.
        RemuxSource::check_packaging(job)
    }

    /// Whether the GPU decodes `video` into the pictures it shows: H.264
    /// (8-bit), HEVC, AV1 or VP9 (8- or 10-bit 4:2:0), progressive, and
    /// Dolby Vision only through a compatible base layer. Thumbnails
    /// (`GpuFrameSampler`) ask the same.
    ///
    /// # Errors
    /// Why it does not.
    pub fn check_source(video: &MediaStream) -> Result<(), String> {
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
        if video.video.is_interlaced {
            return Err("interlaced video is not decoded on the GPU yet".to_owned());
        }
        // Vulkan's 4:2:0 images have even sizes; AV1 and VP9 allow odd ones
        // (H.264 and HEVC code whole blocks).
        let odd = |side: Option<i32>| side.is_some_and(|side| side % 2 == 1);
        if matches!(codec.as_str(), "av1" | "vp9")
            && (odd(video.video.width) || odd(video.video.height))
        {
            return Err(format!(
                "{codec} video at an odd size is not decoded on the GPU"
            ));
        }
        Ok(())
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
        audio_settings: &AudioEncodingSettings,
    ) -> Result<Self, RemuxError> {
        let parts = TranscodeParts::for_job(job, device, tone_mapping, audio_settings)?;
        Self::from_parts(&parts)
    }

    /// Opens `path` to transcode `streams[0]` (H.264, HEVC, AV1 or VP9
    /// video) as `transcoding` says (its subtitle drawn over it, its audio
    /// encoded or copied), as tracks 1, 2, ….
    ///
    /// # Errors
    /// The file cannot be read, a stream cannot be packaged, or the GPU
    /// does not take the encode.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        streams: &[usize],
        transcoding: Transcoding<'_>,
        device: &VideoDevice,
    ) -> Result<Self, RemuxError> {
        let parts = TranscodeParts::new(
            path.to_path_buf(),
            Arc::new(probe.clone()),
            streams.to_vec(),
            transcoding,
            device,
        )?;
        Self::from_parts(&parts)
    }

    /// Opens another transcode of the job `parts` came from: the source
    /// is opened again, nothing else read or made again; its segments
    /// fit the same init segment. Blocking.
    ///
    /// # Errors
    /// The file cannot be read or a stream cannot be packaged.
    pub fn from_parts(parts: &TranscodeParts) -> Result<Self, RemuxError> {
        let settings = parts.encode.settings;
        let source = RemuxSource::open(
            &parts.path,
            &parts.probe,
            &parts.streams,
            DolbyVisionSignal::Drop,
            parts.audio.as_ref(),
        )?;
        let subtitles = match &parts.burn_in {
            Some(burn_in) => Some(BurntSubtitles::open(
                burn_in,
                &source,
                &parts.probe,
                parts.streams[0],
                &settings,
            )?),
            None => None,
        };
        let input = source.tracks()[0].clone();
        if !input.is_video() || !matches!(input.codec.as_str(), "h264" | "hevc" | "av1" | "vp9") {
            return Err(RemuxError::UnsupportedCodec(input.codec));
        }
        let quality = QualityLevel {
            default: settings.quality_level,
            wanted: settings.quality_level,
            levels: parts.levels,
            held_back: Arc::clone(&parts.held_back),
        };
        let output = encoded_track(&input, parts.encode.codec, &settings, parts.config.clone());
        let mut tracks = source.tracks().to_vec();
        tracks[0] = output;
        Ok(Self {
            source,
            input,
            tracks,
            encode: parts.encode,
            subtitles,
            quality,
        })
    }

    /// The encode quality level the next segment is made at.
    #[must_use]
    pub fn quality_level(&self) -> u32 {
        self.quality.level()
    }

    /// Whether the playback has the GPU to itself: its next segments are
    /// encoded at the quality level `gpu_encode_settings::quality_level`
    /// gives (within the device's).
    pub fn set_alone(&mut self, alone: bool) {
        self.quality.wanted = gpu_encode_settings::quality_level(self.encode.codec, alone)
            .min(self.quality.levels.saturating_sub(1));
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
        let mut side = match &self.subtitles {
            Some(BurntSubtitles::Pictures(pictures)) => Some(SideStream::new(pictures.stream)),
            _ => None,
        };
        let mut collected = self
            .source
            .read_packets(window, VideoCut::Decode, side.as_mut())?;
        if let (Some(BurntSubtitles::Pictures(subtitles)), Some(side)) = (&mut self.subtitles, side)
        {
            let from = window
                .start
                .map_or(i64::MIN, |start| start / TICKS_PER_MICROSECOND);
            subtitles.timeline.feed(from, &side.packets);
        }
        let mut samples = Vec::with_capacity(collected.len());
        let video = collected.remove(0);
        let rest: Vec<Vec<TimedSample>> = collected
            .into_iter()
            .zip(&self.tracks[1..])
            .map(|(collected, track)| segment_window::timed_samples(track, collected))
            .collect();
        let mut encoding = Encoding {
            input: &self.input,
            encode: &self.encode,
            subtitles: self.subtitles.as_mut(),
            window,
            quality: &self.quality,
            config: &self.tracks[0].codec_config,
        };
        samples.push(encoding.run(device, video.packets())?);
        samples.extend(rest);
        if let Some(audio) = self.source.encoded_audio(window)? {
            samples.push(audio);
        }
        Ok(samples)
    }
}

/// The track of the video encoded as `codec` with `settings`, its
/// parameter sets `config`, in place of `input`.
fn encoded_track(
    input: &RemuxTrack,
    codec: GpuOutputCodec,
    settings: &EncodeSettings,
    config: Vec<u8>,
) -> RemuxTrack {
    // `hvc1` as Jellyfin tags HEVC: parameter sets in the record only.
    let (fourcc, config_kind) = match codec {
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
    output.codec = codec.as_str().to_owned();
    output.codec_config = config;
    output
}

/// What a GPU transcode makes of the source: the video encode, a
/// subtitle burnt in, the audio encoded (copied without).
#[derive(Debug, Clone)]
pub struct Transcoding<'plan> {
    /// The video encode.
    pub encode: GpuEncode,
    /// A subtitle burnt into the pictures.
    pub burn_in: Option<SubtitleBurnIn>,
    /// The audio to encode (`None`: copied).
    pub audio: Option<&'plan AudioPlan>,
}

/// One segment's video encode.
struct Encoding<'job> {
    input: &'job RemuxTrack,
    encode: &'job GpuEncode,
    subtitles: Option<&'job mut BurntSubtitles>,
    window: SegmentWindow,
    quality: &'job QualityLevel,
    /// The codec configuration record the init segment holds.
    config: &'job [u8],
}

/// The subtitle being drawn: its picture's number in the timeline (none
/// for text) and its bitmaps on the GPU with where they go.
struct ShownSubtitle<'stage> {
    number: Option<u64>,
    bitmaps: Vec<PlacedBitmap<'stage>>,
}

struct PlacedBitmap<'stage> {
    image: OverlayImage<'stage>,
    rect: OverlayRect,
}

/// The GPU objects of one encode.
struct Pipeline<'stage, 'device> {
    stage: &'stage PlaceboStage<'device>,
    encoder: GpuEncoder<'device>,
    /// Made for the first picture, and again when the sequence changes.
    decoder: Option<SourceDecoder<'device>>,
    frame: ScaledFrame<'stage>,
    subtitle: Option<ShownSubtitle<'stage>>,
}

impl<'stage> Pipeline<'stage, '_> {
    /// Draws `showing` (picture `number` of `subtitles`) from now on;
    /// a new picture's bitmaps are uploaded once.
    fn show_picture(
        &mut self,
        showing: Option<(u64, &SubtitlePicture)>,
        subtitles: &PictureSubtitles,
    ) -> Result<(), RemuxError> {
        let Some((number, picture)) = showing else {
            self.subtitle = None;
            return Ok(());
        };
        if self
            .subtitle
            .as_ref()
            .is_some_and(|shown| shown.number == Some(number))
        {
            return Ok(());
        }
        let mut bitmaps = Vec::with_capacity(picture.bitmaps.len());
        for bitmap in &picture.bitmaps {
            let Some(rect) =
                subtitles
                    .scaling
                    .place(subtitles.canvas_width, subtitles.canvas_height, bitmap)
            else {
                continue;
            };
            if bitmap.width == 0 || bitmap.height == 0 {
                continue;
            }
            let stage: &'stage PlaceboStage<'_> = self.stage;
            let image = stage
                .upload_overlay(bitmap.width, bitmap.height, &bitmap.rgba)
                .map_err(gpu_error)?;
            bitmaps.push(PlacedBitmap { image, rect });
        }
        self.subtitle = Some(ShownSubtitle {
            number: Some(number),
            bitmaps,
        });
        Ok(())
    }

    /// Draws the text subtitle `frame` from now on (uploaded once).
    fn show_text(&mut self, frame: RasterFrame) -> Result<(), RemuxError> {
        let bitmap = match frame {
            RasterFrame::Unchanged => return Ok(()),
            RasterFrame::Empty => {
                self.subtitle = None;
                return Ok(());
            }
            RasterFrame::Bitmap(bitmap) => bitmap,
        };
        let stage: &'stage PlaceboStage<'_> = self.stage;
        let image = stage
            .upload_overlay(bitmap.width, bitmap.height, &bitmap.rgba)
            .map_err(gpu_error)?;
        #[expect(clippy::cast_precision_loss, reason = "frame sizes fit 24 bits")]
        let rect = OverlayRect {
            left: bitmap.x as f32,
            top: bitmap.y as f32,
            width: bitmap.width as f32,
            height: bitmap.height as f32,
        };
        self.subtitle = Some(ShownSubtitle {
            number: None,
            bitmaps: vec![PlacedBitmap { image, rect }],
        });
        Ok(())
    }

    /// Renders the picture decoded into `slot` (in `gpu_encode`'s source
    /// colours, with `hdr`) with `film_grain` added and the subtitle
    /// shown drawn over it, for the encoder, and encodes it as `kind`
    /// allows.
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
        let mut overlays = Vec::new();
        for bitmap in self.subtitle.iter().flat_map(|shown| &shown.bitmaps) {
            overlays.push(Overlay {
                image: &bitmap.image,
                left: bitmap.rect.left,
                top: bitmap.rect.top,
                width: bitmap.rect.width,
                height: bitmap.rect.height,
            });
        }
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
                &overlays,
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
        &mut self,
        device: &VideoDevice,
        packets: &[Packet],
    ) -> Result<Vec<TimedSample>, RemuxError> {
        let stream = self.parse(packets)?;
        if let Some(BurntSubtitles::Text(text)) = self.subtitles.as_deref_mut() {
            // This encode starts with nothing drawn.
            text.rasterizer.forget();
        }
        let stage = PlaceboStage::new(device).map_err(gpu_error)?;
        stage.set_tone_mapping(self.encode.tone_mapping);
        let encoder = self.encoder(device)?;
        let frame = encoder.new_frame(&stage).map_err(gpu_error)?;
        let mut pipeline = Pipeline {
            stage: &stage,
            encoder,
            decoder: None,
            frame,
            subtitle: None,
        };
        self.encode_all(device, stream, &mut pipeline, packets)
    }

    /// The segment's encoder, at the quality level wanted unless an
    /// encoder there cannot be made or writes other parameter sets than
    /// the init segment holds (`QualityLevel::encoder`).
    fn encoder<'device>(
        &self,
        device: &'device VideoDevice,
    ) -> Result<GpuEncoder<'device>, RemuxError> {
        let settings = self.encode.settings;
        self.quality.encoder(
            self.config,
            |level| {
                let leveled = EncodeSettings {
                    quality_level: level,
                    ..settings
                };
                GpuEncoder::new(device, self.encode.codec, &leveled).map_err(gpu_error)
            },
            GpuEncoder::codec_config,
        )
    }

    /// Draws the subtitle showing at video time `pts` from now on.
    fn show_subtitle(
        &mut self,
        pipeline: &mut Pipeline<'_, '_>,
        pts: i64,
    ) -> Result<(), RemuxError> {
        let time_base = self.input.time_base;
        match self.subtitles.as_deref_mut() {
            None => Ok(()),
            Some(BurntSubtitles::Pictures(pictures)) => {
                let time = foxden_probe::rescale(
                    pts,
                    time_base.num * MICROSECONDS_PER_SECOND,
                    time_base.den,
                );
                pipeline.show_picture(pictures.timeline.showing(time), pictures)
            }
            Some(BurntSubtitles::Text(text)) => {
                let time = burnt_subtitles::text_time(pts, time_base);
                pipeline.show_text(text.rasterizer.render(time))
            }
        }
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
        &mut self,
        device: &'device VideoDevice,
        mut stream: SourceStream,
        pipeline: &mut Pipeline<'_, 'device>,
        packets: &[Packet],
    ) -> Result<Vec<TimedSample>, RemuxError> {
        let stream_slots = stream.slot_count().unwrap_or(1);
        let mut visible: Option<VisibleRect> = None;
        let mut hdr = HdrMetadata::default();
        let mut encoded: Vec<TimedSample> = Vec::new();
        let mut next_pts: Option<i64> = None;
        while let Some(event) = stream.next_event() {
            match event {
                SourceEvent::Decode(picture) => {
                    let previous = pipeline.decoder.take();
                    let slot_count = picture.slot_count().unwrap_or(stream_slots);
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
                    self.show_subtitle(pipeline, pts)?;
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
pub(crate) enum SampleFraming {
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
    pub(crate) fn try_new(codec: &str, config: &[u8]) -> Result<Self, RemuxError> {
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

    pub(crate) fn convert<'packet>(
        &self,
        packet: &'packet Packet,
    ) -> Result<Cow<'packet, [u8]>, RemuxError> {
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

/// Ticks (`ticks::PER_SECOND`) per microsecond.
const TICKS_PER_MICROSECOND: i64 = ticks::PER_SECOND / MICROSECONDS_PER_SECOND;

/// Why `job` cannot burn `subtitle` into `video` on the GPU, if so: an
/// embedded PGS or VobSub track with a known output size only.
fn check_burn_in(
    job: &EncodingJob,
    video: &MediaStream,
    subtitle: &MediaStream,
) -> Result<(), String> {
    let codec = subtitle.codec.as_deref().unwrap_or_default();
    if subtitle.is_external {
        return Err(format!("the external {codec} subtitle is burnt in"));
    }
    if PictureSubtitleCodec::from_name(codec).is_none() {
        return Err(format!("the {codec} subtitle is burnt in"));
    }
    if SubtitleScaling::for_job(job, video, subtitle).is_none() {
        return Err("the subtitle's output size is unknown".to_owned());
    }
    Ok(())
}

/// The text subtitle `job` burns in, from its file (none when it has
/// none, as the ffmpeg arguments draw none).
fn text_burn_in(job: &EncodingJob) -> Result<Option<SubtitleBurnIn>, RemuxError> {
    let (Some(subtitle), Some(file)) = (job.burnt_text_subtitle(), &job.text_subtitle_file) else {
        return Ok(None);
    };
    let bytes = std::fs::read(&file.path)
        .map_err(|error| RemuxError::read(format!("{}: {error}", file.path.display())))?;
    let format = file
        .path
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned())
        .unwrap_or_default();
    let charset = file.charset.as_deref().filter(|_| subtitle.is_external);
    let script = BurnInScript::from_file(&bytes, &format, charset)
        .ok_or(RemuxError::UnsupportedCodec(format))?;
    Ok(Some(SubtitleBurnIn::Text {
        script,
        fonts: file.fonts.clone(),
    }))
}

pub(crate) fn gpu_error(error: GpuError) -> RemuxError {
    RemuxError::Gpu(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::QualityLevel;
    use crate::remux_error::RemuxError;

    /// The init segment's parameter sets.
    const CONFIG: &[u8] = b"level 0";

    /// Level 2 wanted of four, held back as `held_back` says.
    fn wanting_level_2(held_back: &Arc<AtomicBool>) -> QualityLevel {
        QualityLevel {
            default: 0,
            wanted: 2,
            levels: 4,
            held_back: Arc::clone(held_back),
        }
    }

    /// An encoder is its level and the parameter sets it writes.
    fn record(encoder: &(u32, Vec<u8>)) -> Option<Vec<u8>> {
        Some(encoder.1.clone())
    }

    #[test]
    fn a_gpu_encoder_that_cannot_be_made_at_the_level_falls_back() {
        let held_back = Arc::default();
        let quality = wanting_level_2(&held_back);
        let tried = RefCell::new(Vec::new());
        let make = |level| {
            tried.borrow_mut().push(level);
            if level == 2 {
                Err(RemuxError::Gpu("out of memory".to_owned()))
            } else {
                Ok((level, CONFIG.to_vec()))
            }
        };
        let encoder = quality.encoder(CONFIG, make, record).expect("level 0");
        assert_eq!(encoder.0, 0, "made at the default");
        assert_eq!(quality.level(), 0, "held back");
        // Another lane of the playback goes to level 0 at once.
        let other = wanting_level_2(&held_back);
        other.encoder(CONFIG, make, record).expect("level 0");
        assert_eq!(*tried.borrow(), vec![2, 0, 0], "level 2 tried once");
    }

    #[test]
    fn a_gpu_encoder_writing_other_parameter_sets_is_held_back_or_fails() {
        let held_back = Arc::default();
        let quality = wanting_level_2(&held_back);
        let other_sets = |level| {
            Ok((
                level,
                if level == 2 {
                    b"other".to_vec()
                } else {
                    CONFIG.to_vec()
                },
            ))
        };
        let encoder = quality
            .encoder(CONFIG, other_sets, record)
            .expect("level 0");
        assert_eq!((encoder.0, quality.level()), (0, 0), "held back");
        let same = |level| Ok((level, CONFIG.to_vec()));
        let kept = wanting_level_2(&Arc::default());
        assert_eq!(kept.encoder(CONFIG, same, record).expect("level 2").0, 2);
        // At the default level the parameter sets must be the init
        // segment's: samples carry none.
        let changed = |level| Ok((level, b"another device".to_vec()));
        assert!(matches!(
            kept.encoder(CONFIG, changed, record),
            Err(RemuxError::Gpu(_))
        ));
    }
}
