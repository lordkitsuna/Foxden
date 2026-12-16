//! `AudioSegments`: a job's audio transcoded natively for HLS, one
//! segment per request, segments joining without gaps.
//!
//! Every request agrees on one grid of encoded frames: frame `k` starts
//! at output sample `k * 1024` from the file's start time (frame -1 is
//! the encoder's priming, hidden by the init segment's edit as a copied
//! AAC track's is). A segment carries the frames whose times fall inside
//! it, as copied audio does. Each request encodes from a few frames
//! before its first, at an output sample whose input position is a
//! whole input sample: from there the resampler's output is the same
//! as one continuous run's, so the segments differ from a continuous
//! encode only in the encoder's choices around the joins.

use std::path::Path;

use foxden_audio::AudioCodec;
use foxden_audio::AudioError;
use foxden_audio::AudioSpec;
use foxden_audio::ChannelLayout;
use foxden_audio::CodecDirection;
use foxden_audio::DecoderConfig;
use foxden_audio::EncodedFrame;
use foxden_audio::SampleType;
use foxden_core::MediaStream;
use foxden_probe::ProbeResult;
use foxden_probe::Rational;

use crate::audio_arguments;
use crate::audio_arguments::AudioEncodingSettings;
use crate::audio_mix::AudioMix;
use crate::audio_sample_entry::AudioSampleEntry;
use crate::audio_transcode;
use crate::audio_transcode::AudioSource;
use crate::audio_transcode::AudioTarget;
use crate::audio_transcode::AudioTranscode;
use crate::audio_transcode::SampleGrid;
use crate::down_mix_algorithm;
use crate::encoding_job::EncodingJob;
use crate::init_segment::Fmp4Track;
use crate::init_segment::TrackKind;
use crate::remux_error::RemuxError;
use crate::remux_track::RemuxTrack;
use crate::segment_window::SegmentWindow;
use crate::segment_window::TimedSample;
use crate::source_demuxer::SourceDemuxer;
use crate::track_timing::TrackTiming;

/// Frames encoded before a segment's first and dropped, so the
/// encoder's state has settled by the join.
const WARM_UP_FRAMES: i64 = 4;
/// Samples in an AAC frame.
const AAC_FRAME: i64 = 1024;

/// A job's audio to encode: the stream as Jellyfin stores it (its
/// layout picks the downmix filter) and what is asked of it.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioPlan {
    /// The stream as Jellyfin stores it.
    pub stored: MediaStream,
    /// The codec, bit rate, channels, rate and downmix asked for.
    pub target: AudioTarget,
}

impl AudioPlan {
    /// The plan for `job`'s audio when it is transcoded; none when it is
    /// copied or absent, or its codec is unknown here.
    #[must_use]
    pub fn for_job(job: &EncodingJob, settings: &AudioEncodingSettings) -> Option<Self> {
        if job.copies_audio() {
            return None;
        }
        Some(Self {
            stored: job.audio_stream.clone()?,
            target: AudioSegments::target(job, settings)?,
        })
    }
}

/// A job's audio stream, encoded segment by segment.
#[derive(Debug)]
pub struct AudioSegments {
    demuxer: SourceDemuxer,
    stream: usize,
    source: AudioSource,
    target: AudioTarget,
    track: RemuxTrack,
    /// The file's start time (where `-ss` counts from) as a sample
    /// position at the source's rate.
    source_origin: i64,
    /// The same time at the output rate: the track time of output
    /// sample 0.
    origin: i64,
    /// Where the source's first packet decodes, and its length: the
    /// grid decoded audio is placed on, the same in every request.
    grid: Option<SampleGrid>,
    /// Output samples per encoded frame.
    frame: i64,
    /// Transcodes start at multiples of this many output samples: whole
    /// frames at whole input samples.
    alignment: i64,
}

impl AudioSegments {
    /// Whether `job`'s audio is transcoded and the native path makes it:
    /// AAC out, the source codec decoded natively, a mix ffmpeg makes.
    ///
    /// # Errors
    /// Why the audio is left to ffmpeg.
    pub fn check(job: &EncodingJob) -> Result<(), String> {
        let Some(stream) = &job.audio_stream else {
            return Err("there is no audio stream".to_owned());
        };
        let codec = stream.codec.as_deref().unwrap_or_default();
        let output = job.output_audio_codec.as_deref().unwrap_or_default();
        let target = Self::target(job, &AudioEncodingSettings::default())
            .ok_or_else(|| format!("{output} audio is not encoded natively"))?;
        if target.codec != AudioCodec::Aac
            || !foxden_audio::is_enabled(CodecDirection::Encode, target.codec)
        {
            return Err(format!("{output} audio is not encoded natively"));
        }
        let decodable = AudioCodec::from_ffmpeg_name(codec)
            .is_some_and(|source| foxden_audio::is_enabled(CodecDirection::Decode, source));
        if !decodable {
            return Err(format!("{codec} audio is not decoded natively"));
        }
        // The native AAC decoder takes AAC-LC in mono or stereo only.
        let plain_aac = stream.audio.channels.is_none_or(|channels| channels <= 2)
            && stream
                .profile
                .as_deref()
                .is_none_or(|profile| profile.eq_ignore_ascii_case("LC"));
        if codec.eq_ignore_ascii_case("aac") && !plain_aac {
            return Err(format!(
                "{} AAC is not decoded natively",
                stream.profile.as_deref().unwrap_or("multichannel")
            ));
        }
        let layout = input_layout(
            stream.audio.channel_layout.as_deref(),
            stream.audio.channels,
        )
        .ok_or_else(|| format!("the {codec} audio's channels are unknown"))?;
        let mix = AudioMix {
            input: layout,
            stored_layout: down_mix_algorithm::channel_layout(stream),
            output_channels: target.channels,
        };
        if mix
            .stages(target.down_mix.as_ref(), SampleType::Float)
            .is_none()
        {
            return Err(format!(
                "the {codec} audio's {} channels are not mixed natively",
                layout.channel_count()
            ));
        }
        Ok(())
    }

    /// What `job` asks of its audio, as ffmpeg's HLS arguments say
    /// (`DynamicHlsController.GetAudioArguments`): the downmix filters
    /// only for video requests; none when the codec is unknown here.
    #[must_use]
    pub fn target(job: &EncodingJob, settings: &AudioEncodingSettings) -> Option<AudioTarget> {
        let stream = job.audio_stream.as_ref()?;
        let encoder = audio_arguments::audio_encoder(job.output_audio_codec.as_deref()?);
        let codec = AudioCodec::from_ffmpeg_name(&encoder)?;
        let lossless = job.actual_audio_codec().is_some_and(|codec| {
            audio_arguments::LOSSLESS_AUDIO
                .iter()
                .any(|lossless| lossless.eq_ignore_ascii_case(codec))
        });
        let bit_rate = job
            .output_audio_bitrate
            .filter(|_| !lossless)
            .and_then(|rate| u32::try_from(rate).ok());
        let sample_rate = job
            .output_audio_sample_rate()
            .and_then(|rate| u32::try_from(rate).ok())
            .or_else(|| (stream.codec_tag.as_deref() == Some("ac-4")).then_some(48_000));
        Some(AudioTarget {
            codec,
            bit_rate,
            channels: job
                .output_audio_channels
                .and_then(|channels| u16::try_from(channels).ok()),
            sample_rate,
            down_mix: job.is_video_request.then_some(*settings),
        })
    }

    /// Opens `path` to encode stream `stream` (an ffprobe index) as
    /// `plan` says, as track `track_id`.
    ///
    /// # Errors
    /// The file cannot be read, or the stream is not transcoded natively.
    pub fn open(
        path: &Path,
        probe: &ProbeResult,
        stream: usize,
        plan: &AudioPlan,
        track_id: u32,
    ) -> Result<Self, RemuxError> {
        let target = plan.target;
        if target.codec != AudioCodec::Aac {
            return Err(RemuxError::UnsupportedCodec(
                target.codec.ffmpeg_name().to_owned(),
            ));
        }
        let mut demuxer = SourceDemuxer::open(path)?;
        demuxer.select_streams(&[stream]);
        let source = audio_source(&demuxer, probe, stream, &plan.stored)?;
        let grid = packet_grid(&mut demuxer, &source)?;
        let probe_transcode =
            AudioTranscode::try_new(source.clone(), target, 0).map_err(audio_error)?;
        let output = probe_transcode.output_spec();
        let start_seconds: f64 = probe
            .format
            .start_time
            .as_deref()
            .and_then(|time| time.parse().ok())
            .unwrap_or(0.0);
        let origin = seconds_at(start_seconds, output.sample_rate);
        let language = probe
            .streams
            .get(stream)
            .and_then(|info| info.tags.get("language").cloned());
        let track = EncodedTrack {
            stream,
            track_id,
            output,
            first_time: origin - i64::from(probe_transcode.delay()),
            extradata: probe_transcode.extradata().to_vec(),
            bit_rate: target.bit_rate.unwrap_or(0),
            language,
        }
        .remux_track()?;
        let rate = source.decoder.spec.sample_rate;
        Ok(Self {
            demuxer,
            stream,
            source_origin: seconds_at(start_seconds, rate),
            origin,
            grid,
            frame: AAC_FRAME,
            alignment: alignment(AAC_FRAME, rate, output.sample_rate),
            source,
            target,
            track,
        })
    }

    /// The encoded track.
    #[must_use]
    pub fn track(&self) -> &RemuxTrack {
        &self.track
    }

    /// The frames of the segment `window`, timed on the track's grid.
    ///
    /// # Errors
    /// Reading or transcoding fails.
    pub fn samples(&mut self, window: SegmentWindow) -> Result<Vec<TimedSample>, RemuxError> {
        let first = window.start.map_or(-1, |start| self.first_frame_at(start));
        let start = if window.start.is_some() {
            ((first - WARM_UP_FRAMES) * self.frame)
                .div_euclid(self.alignment)
                .max(0)
                * self.alignment
        } else {
            0
        };
        let input_rate = i64::from(self.source.decoder.spec.sample_rate);
        let output_rate = i64::from(self.track.track.timescale);
        // Exact: `start` is a multiple of the alignment.
        let input_start = self.source_origin + start * input_rate / output_rate;
        let mut transcode = AudioTranscode::try_new(self.source.clone(), self.target, input_start)
            .map_err(audio_error)?;
        if let Some(grid) = self.grid {
            transcode.set_grid(grid);
        }
        let time_base = self.source.time_base;
        let seek_to = audio_transcode::seek_time(
            self.source.decoder.codec,
            foxden_probe::rescale(input_start, time_base.den, time_base.num * input_rate),
            time_base,
        );
        self.demuxer.seek(self.stream, seek_to)?;
        let mut samples = Vec::new();
        let first_sample = first * self.frame;
        loop {
            let packet = self.demuxer.next_packet()?;
            let frames = match &packet {
                Some(packet) if packet.stream_index == self.stream => {
                    transcode.push(packet).map_err(audio_error)?
                }
                Some(_) => continue,
                None => transcode.finish().map_err(audio_error)?,
            };
            for frame in frames {
                let position = start + frame.pts;
                if position < first_sample {
                    continue;
                }
                let pts = self.origin + position;
                if window.end.is_some_and(|end| self.track.ticks(pts) >= end) {
                    return Ok(samples);
                }
                samples.push(timed(pts, frame));
            }
            if packet.is_none() {
                return Ok(samples);
            }
        }
    }

    /// The first frame whose time is at or after `start` (ticks).
    fn first_frame_at(&self, start: i64) -> i64 {
        let time = self.track.time_of_ticks(start) - self.origin;
        let mut frame = (time.div_euclid(self.frame) - 1).max(-1);
        while self.track.ticks(self.origin + frame * self.frame) < start {
            frame += 1;
        }
        frame
    }
}

/// The stream as the decoder needs it.
fn audio_source(
    demuxer: &SourceDemuxer,
    probe: &ProbeResult,
    stream: usize,
    stored: &MediaStream,
) -> Result<AudioSource, RemuxError> {
    let info = probe.streams.get(stream).ok_or(RemuxError::NoStreams)?;
    let codec_name = info.codec_name.clone().unwrap_or_default();
    let codec = AudioCodec::from_ffmpeg_name(&codec_name)
        .ok_or_else(|| RemuxError::UnsupportedCodec(codec_name.clone()))?;
    let unsupported = |field: &'static str, value: String| RemuxError::UnsupportedValue {
        codec: codec_name.clone(),
        field,
        value,
    };
    let rate: u32 = info
        .sample_rate
        .as_deref()
        .and_then(|rate| rate.parse().ok())
        .ok_or_else(|| unsupported("sample rate", "none".to_owned()))?;
    let channels = info
        .channels
        .and_then(|channels| i32::try_from(channels).ok());
    let layout = input_layout(info.channel_layout.as_deref(), channels)
        .ok_or_else(|| unsupported("channel layout", format!("{:?}", info.channel_layout)))?;
    let demuxed = demuxer
        .streams()
        .iter()
        .find(|found| found.index == stream)
        .ok_or_else(|| RemuxError::UnsupportedCodec(codec_name.clone()))?;
    Ok(AudioSource {
        decoder: DecoderConfig {
            codec,
            spec: AudioSpec::new(rate, layout.channel_count()),
            extradata: audio_transcode::decoder_extradata(
                codec,
                demuxer.is_matroska(),
                &demuxed.codec_private,
            ),
        },
        layout,
        stored_layout: down_mix_algorithm::channel_layout(stored),
        time_base: demuxed.time_base,
    })
}

/// What the encoded AAC track is made from.
struct EncodedTrack {
    stream: usize,
    track_id: u32,
    output: AudioSpec,
    /// The priming frame's time on the track.
    first_time: i64,
    extradata: Vec<u8>,
    bit_rate: u32,
    language: Option<String>,
}

impl EncodedTrack {
    /// The track, its priming moved before the start by the edit (as a
    /// copied AAC track's is).
    fn remux_track(self) -> Result<RemuxTrack, RemuxError> {
        let entry = AudioSampleEntry::for_encoded(
            "aac",
            self.output,
            &self.extradata,
            self.bit_rate,
            self.track_id,
        )?;
        let shift = (-self.first_time).max(0);
        Ok(RemuxTrack {
            stream: self.stream,
            track: Fmp4Track {
                track_id: self.track_id,
                kind: TrackKind::Audio,
                timescale: self.output.sample_rate,
                sample_entry: entry.to_bytes(),
                edit_media_time: u32::try_from(shift).ok().filter(|shift| *shift > 0),
                language: self.language,
            },
            time_base: Rational {
                num: 1,
                den: i64::from(self.output.sample_rate),
            },
            timing: TrackTiming {
                shift,
                reorder_depth: 0,
                frame_duration: AAC_FRAME,
                guess_decode_times: false,
            },
            codec: "aac".to_owned(),
            codec_config: self.extradata,
        })
    }
}

fn timed(pts: i64, frame: EncodedFrame) -> TimedSample {
    TimedSample {
        pts,
        dts: pts,
        duration: i64::from(frame.duration),
        keyframe: true,
        data: frame.data,
    }
}

/// The layout of a stream probed with `layout` and `channels`.
fn input_layout(layout: Option<&str>, channels: Option<i32>) -> Option<ChannelLayout> {
    let channels = channels.and_then(|channels| u16::try_from(channels).ok());
    layout
        .and_then(ChannelLayout::from_name)
        .filter(|layout| channels.is_none_or(|channels| layout.channel_count() == channels))
        .or_else(|| ChannelLayout::default_for(channels?))
}

/// Where the stream's first packet decodes and how long it is, from
/// the start of the file.
fn packet_grid(
    demuxer: &mut SourceDemuxer,
    source: &AudioSource,
) -> Result<Option<SampleGrid>, RemuxError> {
    let mut decoder = foxden_audio::open_decoder(&source.decoder).map_err(audio_error)?;
    let rate = source.decoder.spec.sample_rate;
    let mut grid = None;
    while let Some(packet) = demuxer.next_packet()? {
        let Some(pts) = packet.pts else {
            break;
        };
        let decoded = decoder.decode(&packet.data).map_err(audio_error)?;
        if !decoded.is_empty() {
            grid = Some(SampleGrid {
                origin: audio_transcode::sample_position(pts, source.time_base, rate),
                length: i64::try_from(decoded.frame_count()).unwrap_or(i64::MAX),
            });
            break;
        }
    }
    Ok(grid)
}

/// `seconds` as a sample position at `rate`, rounded.
fn seconds_at(seconds: f64, rate: u32) -> i64 {
    #[expect(clippy::cast_possible_truncation, reason = "a start time")]
    let position = (seconds * f64::from(rate)).round() as i64;
    position
}

/// The smallest step of output samples that is a whole number of
/// `frame`s and maps to a whole number of input samples.
fn alignment(frame: i64, input_rate: u32, output_rate: u32) -> i64 {
    let output_rate = i64::from(output_rate);
    let step = output_rate / gcd(i64::from(input_rate), output_rate);
    frame / gcd(frame, step) * step
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs().max(1)
}

fn audio_error(error: AudioError) -> RemuxError {
    RemuxError::Audio(error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn alignments_make_whole_frames_of_whole_input_samples() {
        assert_eq!(super::alignment(1024, 48_000, 48_000), 1024);
        // 44.1 to 48 kHz: 160 output samples are 147 input samples.
        assert_eq!(super::alignment(1024, 44_100, 48_000), 5120);
        assert_eq!(super::alignment(1024, 96_000, 48_000), 1024);
        assert_eq!(super::alignment(1024, 22_050, 44_100), 1024);
    }

    #[test]
    fn layouts_fall_back_to_the_channel_count() {
        let stereo = super::input_layout(Some("stereo"), Some(2)).expect("named");
        assert_eq!(stereo.channel_count(), 2);
        let guessed = super::input_layout(Some("unknown"), Some(6)).expect("guessed");
        assert_eq!(guessed.channel_count(), 6);
        let mismatched = super::input_layout(Some("stereo"), Some(6)).expect("guessed");
        assert_eq!(mismatched.channel_count(), 6);
    }
}
