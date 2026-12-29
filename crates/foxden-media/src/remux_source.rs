//! `RemuxSource`: a source file packaged as HLS fMP4 segments without
//! re-encoding: the init segment, and media segment `n` of a
//! `SegmentPlan` made on its own (each request reads only its part of the
//! file) yet lining up with its neighbours.

use std::path::Path;

use foxden_core::ticks;
use foxden_probe::DemuxStream;
use foxden_probe::Packet;
use foxden_probe::ProbeResult;

use crate::audio_arguments::AudioEncodingSettings;
use crate::audio_segments::AudioPlan;
use crate::audio_segments::AudioSegments;
use crate::encoding_job::EncodingJob;
use crate::hdr_metadata_removal::HdrMetadataRemoval;
use crate::init_segment::InitSegment;
use crate::job_streams::JobStreams;
use crate::media_segment::Fmp4Sample;
use crate::media_segment::MediaSegment;
use crate::media_segment::TrackFragment;
use crate::media_source::MediaProtocol;
use crate::remux_error::RemuxError;
use crate::remux_track;
use crate::remux_track::RemuxTrack;
use crate::segment_plan::SegmentPlan;
use crate::segment_window;
use crate::segment_window::Collected;
use crate::segment_window::SegmentWindow;
use crate::segment_window::SideStream;
use crate::segment_window::TimedSample;
use crate::segment_window::VideoCut;
use crate::source_demuxer::SourceDemuxer;
use crate::track_timing::MEASURED_PACKETS;
use crate::ts_packager::TsPackager;
use crate::video_arguments;
use crate::video_sample_entry::DolbyVisionSignal;

/// How far before a segment's start reading begins, so audio presenting
/// just after the cut is not missed.
const SEEK_MARGIN_TICKS: i64 = ticks::PER_SECOND;
/// Packets read at most while measuring the tracks.
const MEASURE_LIMIT: usize = 20_000;

/// Containers the native demuxers read, by their probed names.
const DEMUXED_CONTAINERS: [&str; 8] =
    ["mkv", "matroska", "webm", "mp4", "mov", "m4v", "m4a", "3gp"];
/// Video codecs packaged in fMP4 segments.
const FMP4_VIDEO: &[&str] = &["h264", "hevc", "av1", "vp9"];
/// Audio codecs packaged in fMP4 segments.
const FMP4_AUDIO: &[&str] = &["aac", "alac", "mp3", "mp2", "ac3", "eac3", "opus", "flac"];
/// Video codecs packaged in MPEG-TS segments.
const TS_VIDEO: &[&str] = &["h264", "hevc"];
/// Audio codecs packaged in MPEG-TS segments.
const TS_AUDIO: &[&str] = &["aac", "mp3", "mp2", "ac3", "eac3"];

/// A source file being packaged.
#[derive(Debug)]
pub struct RemuxSource {
    demuxer: SourceDemuxer,
    /// Every track written: the copied ones, then the encoded audio.
    tracks: Vec<RemuxTrack>,
    /// The audio encoded here, the last track.
    audio: Option<AudioSegments>,
}

impl RemuxSource {
    /// Whether `job` is a remux this packager serves: every stream it
    /// sends copied, from a container demuxed natively, in codecs its
    /// segment container (MPEG-TS unless "mp4") packages. Other jobs need
    /// the transcoder.
    #[must_use]
    pub fn serves(job: &EncodingJob) -> bool {
        Self::check(job).is_ok()
    }

    /// `serves`, with the reason when it does not.
    ///
    /// # Errors
    /// Why the job is not a remux this packager serves.
    pub fn check(job: &EncodingJob) -> Result<(), String> {
        if job.video_stream.is_none() && job.audio_stream.is_none() {
            return Err("there is no stream to send".to_owned());
        }
        if let Some(stream) = &job.video_stream {
            let codec = stream.codec.as_deref().unwrap_or_default();
            if !job.copies_video() {
                return Err(format!("the {codec} video is transcoded"));
            }
            if HdrMetadataRemoval::plan(&job.request, stream) != HdrMetadataRemoval::None {
                return Err(format!(
                    "the {codec} copy must drop dynamic HDR metadata, which only ffmpeg does"
                ));
            }
        }
        Self::check_packaging(job)
    }

    /// The part of `check` a transcode of the video shares: the source is
    /// a local file, its container is demuxed natively, the video codec
    /// goes into the segments (as sent: copied or encoded), and the audio
    /// is copied in a codec they carry.
    ///
    /// # Errors
    /// Why the job's streams cannot be packaged.
    pub fn check_packaging(job: &EncodingJob) -> Result<(), String> {
        if job.media_source.protocol != MediaProtocol::File {
            return Err("a remote source is read by ffmpeg".to_owned());
        }
        let fmp4 = job
            .request
            .segment_container
            .as_deref()
            .is_some_and(|container| container.eq_ignore_ascii_case("mp4"));
        let (video_codecs, audio_codecs, segments) = if fmp4 {
            (FMP4_VIDEO, FMP4_AUDIO, "fMP4")
        } else {
            (TS_VIDEO, TS_AUDIO, "MPEG-TS")
        };
        let known = |list: &[&str], codec: Option<&str>| {
            codec.is_some_and(|codec| list.iter().any(|known| known.eq_ignore_ascii_case(codec)))
        };
        let container = job.media_source.container.as_deref().unwrap_or_default();
        if !container
            .split(',')
            .any(|name| known(&DEMUXED_CONTAINERS, Some(name.trim())))
        {
            return Err(format!("the {container} container is not demuxed natively"));
        }
        if let Some(stream) = &job.video_stream {
            let codec = if job.copies_video() {
                stream.codec.as_deref().unwrap_or_default()
            } else {
                job.output_video_codec.as_deref().unwrap_or_default()
            };
            if !known(video_codecs, Some(codec)) {
                return Err(format!(
                    "{codec} video does not go into {segments} segments"
                ));
            }
        }
        if let Some(stream) = &job.audio_stream {
            let codec = stream.codec.as_deref().unwrap_or_default();
            if stream.is_external {
                return Err("the audio is in a file of its own".to_owned());
            }
            if !job.copies_audio() {
                AudioSegments::check(job)?;
                // Encoded as AAC, which both segment containers carry.
            } else if !known(audio_codecs, Some(codec)) {
                return Err(format!(
                    "{codec} audio does not go into {segments} segments"
                ));
            }
        }
        Ok(())
    }

    /// Opens `path` to package `streams` (ffprobe indexes, video first)
    /// as tracks 1, 2, …, measuring their timing from the file's start;
    /// with `audio`, the last stream is encoded as it says instead of
    /// copied.
    ///
    /// # Errors
    /// The file cannot be read, or a stream cannot be packaged natively.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        streams: &[usize],
        dolby_vision: DolbyVisionSignal,
        audio: Option<&AudioPlan>,
    ) -> Result<Self, RemuxError> {
        let (copied, encoded) = match (audio, streams.split_last()) {
            (_, None) => return Err(RemuxError::NoStreams),
            (Some(_), Some((last, rest))) => (rest, Some(*last)),
            (None, Some(_)) => (streams, None),
        };
        let mut demuxer = SourceDemuxer::open(path)?;
        let first = if copied.is_empty() {
            Vec::new()
        } else {
            first_packets(&mut demuxer, copied)?
        };
        let mut tracks = Vec::with_capacity(streams.len());
        for (position, stream) in copied.iter().enumerate() {
            let track_id = u32::try_from(position + 1).unwrap_or(u32::MAX);
            let packets = &first[position];
            tracks.push(remux_track::remux_track(
                &demuxer,
                probe,
                *stream,
                track_id,
                packets,
                dolby_vision,
            )?);
        }
        let audio = match (audio, encoded) {
            (Some(plan), Some(stream)) => {
                let track_id = u32::try_from(streams.len()).unwrap_or(u32::MAX);
                let segments = AudioSegments::open(path, probe, stream, plan, track_id)?;
                tracks.push(segments.track().clone());
                Some(segments)
            }
            _ => None,
        };
        Ok(Self {
            demuxer,
            tracks,
            audio,
        })
    }

    /// Opens the source of `job` to package its video and audio streams
    /// (the job's choice; Dolby Vision kept), the audio encoded with
    /// `settings` when the job transcodes it, probing the file again for
    /// the codec details the database does not keep.
    ///
    /// # Errors
    /// The source is not a local file, cannot be read or probed, or a
    /// stream cannot be packaged natively.
    pub fn open_job(
        job: &EncodingJob,
        settings: &AudioEncodingSettings,
    ) -> Result<Self, RemuxError> {
        let source = JobStreams::from_job(job)?;
        let audio = AudioPlan::for_job(job, settings);
        let mut remux = Self::open(
            &source.path,
            &source.probe,
            &source.streams,
            DolbyVisionSignal::Keep,
            audio.as_ref(),
        )?;
        // `-tag:v:0`: the entry's type, its contents as stored.
        if let (Some(tag), Some(video)) = (video_arguments::hls_tag(job), remux.tracks.first_mut())
            && video.is_video()
            && let Some(fourcc) = video.track.sample_entry.get_mut(4..8)
        {
            fourcc.copy_from_slice(&tag.fourcc());
        }
        Ok(remux)
    }

    /// The demuxer's description of ffprobe stream `index`.
    #[must_use]
    pub fn demux_stream(&self, index: usize) -> Option<&DemuxStream> {
        self.demuxer
            .streams()
            .iter()
            .find(|stream| stream.index == index)
    }

    /// The packaged tracks.
    #[must_use]
    pub fn tracks(&self) -> &[RemuxTrack] {
        &self.tracks
    }

    /// The init segment.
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

    /// MPEG-TS segment `index` of `plan` (no init segment needed).
    ///
    /// # Errors
    /// A codec MPEG-TS does not carry, the segment is not in the plan, or
    /// reading fails.
    pub fn ts_segment(&mut self, plan: &SegmentPlan, index: usize) -> Result<Vec<u8>, RemuxError> {
        let packager = TsPackager::new(&self.tracks)?;
        let samples = self.segment_samples(plan, index)?;
        packager.segment(samples, index)
    }

    /// Each track's samples in segment `index` of `plan`.
    ///
    /// # Errors
    /// The segment is not in the plan, or reading fails.
    pub fn segment_samples(
        &mut self,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<Vec<TimedSample>>, RemuxError> {
        let window = SegmentWindow::of(plan, index)?;
        self.read_window(window)
    }

    fn read_window(&mut self, window: SegmentWindow) -> Result<Vec<Vec<TimedSample>>, RemuxError> {
        let collected = self.read_packets(window, VideoCut::Keyframe, None)?;
        let mut samples: Vec<Vec<TimedSample>> = self
            .tracks
            .iter()
            .zip(collected)
            .map(|(track, packets)| segment_window::timed_samples(track, packets))
            .collect();
        if let Some(audio) = self.encoded_audio(window)? {
            samples.push(audio);
        }
        Ok(samples)
    }

    /// The encoded audio's frames in `window`, when the audio is encoded.
    ///
    /// # Errors
    /// Reading or encoding fails.
    pub fn encoded_audio(
        &mut self,
        window: SegmentWindow,
    ) -> Result<Option<Vec<TimedSample>>, RemuxError> {
        match self.audio.as_mut() {
            Some(audio) => audio.samples(window).map(Some),
            None => Ok(None),
        }
    }

    /// The tracks copied from the source (read by `read_packets`).
    fn copied_tracks(&self) -> &[RemuxTrack] {
        let encoded = usize::from(self.audio.is_some());
        &self.tracks[..self.tracks.len() - encoded]
    }

    /// Each copied track's packets for `window`, read from a little
    /// before its start (the lead track's keyframe there), video cut as
    /// `cut` says; `side` gets its stream's packets read meanwhile.
    ///
    /// # Errors
    /// Reading fails.
    pub fn read_packets(
        &mut self,
        window: SegmentWindow,
        cut: VideoCut,
        side: Option<&mut SideStream>,
    ) -> Result<Vec<Collected>, RemuxError> {
        let copied = self.copied_tracks().len();
        let Some(lead) = self.tracks[..copied].first() else {
            return Ok(Vec::new());
        };
        let seek_to = window.start.map_or(0, |start| {
            lead.time_of_ticks(start - SEEK_MARGIN_TICKS).max(0)
        });
        self.demuxer.seek(lead.stream, seek_to)?;
        segment_window::collect(&mut self.demuxer, &self.tracks[..copied], window, cut, side)
    }

    /// Media segment `index` of `plan`: video from the first keyframe at or
    /// after the segment's start to the first one at or after its end,
    /// other tracks by presentation time.
    ///
    /// # Errors
    /// The segment is not in the plan, or reading fails.
    pub fn media_segment(
        &mut self,
        plan: &SegmentPlan,
        index: usize,
    ) -> Result<Vec<u8>, RemuxError> {
        let window = SegmentWindow::of(plan, index)?;
        let mut fragments = Vec::new();
        let read = self.read_window(window)?;
        for (track, samples) in self.tracks.iter().zip(read) {
            if !samples.is_empty() {
                fragments.push(fragment(track, samples));
            }
        }
        Ok(MediaSegment {
            sequence_number: u32::try_from(index + 1).unwrap_or(u32::MAX),
            fragments,
        }
        .to_bytes())
    }
}

/// The first packets of each of `streams`, then back to the start.
fn first_packets(
    demuxer: &mut SourceDemuxer,
    streams: &[usize],
) -> Result<Vec<Vec<Packet>>, RemuxError> {
    let mut first = vec![Vec::new(); streams.len()];
    for _ in 0..MEASURE_LIMIT {
        let Some(packet) = demuxer.next_packet()? else {
            break;
        };
        if let Some(position) = streams
            .iter()
            .position(|stream| *stream == packet.stream_index)
            && first[position].len() < MEASURED_PACKETS
        {
            first[position].push(packet);
        }
        if first
            .iter()
            .all(|packets| packets.len() >= MEASURED_PACKETS)
        {
            break;
        }
    }
    demuxer.seek(streams[0], 0)?;
    Ok(first)
}

/// The fMP4 fragment of a track's samples, shifted by its constant shift.
pub fn fragment(track: &RemuxTrack, samples: Vec<TimedSample>) -> TrackFragment {
    let base = samples.first().map_or(0, |sample| sample.dts) + track.timing.shift;
    let mut converted = Vec::with_capacity(samples.len());
    for sample in samples {
        converted.push(Fmp4Sample {
            duration: u32::try_from(sample.duration.max(0)).unwrap_or(0),
            composition_offset: i32::try_from(sample.pts - sample.dts).unwrap_or(0),
            keyframe: sample.keyframe,
            data: sample.data,
        });
    }
    TrackFragment {
        track_id: track.track.track_id,
        base_decode_time: u64::try_from(base).unwrap_or(0),
        samples: converted,
    }
}
