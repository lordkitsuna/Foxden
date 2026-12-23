//! `AudioTranscode`: one audio stream transcoded natively as ffmpeg
//! transcodes it for a job: decoded, cut at the start time to the exact
//! sample (`-ss` with accurate seek), mixed by the `-af` downmix filters,
//! rematrixed and resampled as swresample does for `-ac` and `-ar` (in
//! its order), and encoded. Output packets are timed in output samples
//! from the start, the encoder's priming before 0, as ffmpeg times them
//! without `-copyts`.
//!
//! The caller feeds the stream's packets from `seek_time`: where ffmpeg
//! seeks for codecs whose packets stand alone, so the first packet's
//! time (rounded to milliseconds in Matroska) places the cut where it
//! places ffmpeg's; `PRE_ROLL_MS` earlier for the others, whose first
//! frame ffmpeg decodes without the one before it (damaged, for AAC).

use std::borrow::Cow;
use std::fmt;
use std::fmt::Formatter;

use foxden_audio::AudioCodec;
use foxden_audio::AudioDecoder;
use foxden_audio::AudioEncoder;
use foxden_audio::AudioError;
use foxden_audio::AudioSpec;
use foxden_audio::ChannelLayout;
use foxden_audio::ChannelMixer;
use foxden_audio::DecoderConfig;
use foxden_audio::EncodedFrame;
use foxden_audio::EncoderConfig;
use foxden_audio::PcmBuffer;
use foxden_audio::PcmEncoding;
use foxden_audio::Resampler;
use foxden_audio::SampleType;
use foxden_probe::Packet;
use foxden_probe::Rational;

use crate::audio_arguments::AudioEncodingSettings;
use crate::audio_mix::AudioMix;
use crate::remux_track;
use crate::sample_clock::SampleClock;

/// How far before the start lossy codecs are read: enough for AAC's
/// overlap, Opus's 80 ms pre-roll and MP3's bit reservoir.
pub const PRE_ROLL_MS: i64 = 200;

/// Where to seek the demuxer for a transcode of `codec` from `start`
/// (in `time_base`). Not clamped at 0: near the start the demuxer lands
/// on the first packet, which for AAC in MP4 is the priming one before
/// time 0, needed for the first real frame's overlap.
#[must_use]
pub fn seek_time(codec: AudioCodec, start: i64, time_base: Rational) -> i64 {
    if codec.is_lossless() {
        return start;
    }
    let pre_roll = foxden_probe::rescale(PRE_ROLL_MS, time_base.den, 1000 * time_base.num);
    start - pre_roll
}

/// A decoder's setup bytes from the demuxer's `codec_private`: MP4
/// keeps AAC's `AudioSpecificConfig` inside `esds` in the sample entry,
/// Matroska stores it bare.
#[must_use]
pub fn decoder_extradata(codec: AudioCodec, matroska: bool, codec_private: &[u8]) -> Vec<u8> {
    if codec == AudioCodec::Aac && !matroska {
        remux_track::entry_config(codec_private)
    } else {
        codec_private.to_vec()
    }
}

/// Where a stream's decoded frames lie: whole `length`s from `origin`
/// (sample positions at the source's rate). Frames of that length are
/// placed on it when their time is off by no more than the container's
/// rounding, so that transcodes started anywhere in the stream agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleGrid {
    /// Where a frame starts (a sample position at the source's rate).
    pub origin: i64,
    /// Samples per decoded frame.
    pub length: i64,
}

/// The stream to transcode.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSource {
    /// The codec, the decoded rate and channels, and the setup bytes.
    pub decoder: DecoderConfig,
    /// The layout the probe gives the stream, which the decoded audio
    /// has when its channel count agrees.
    pub layout: ChannelLayout,
    /// The layout Jellyfin knows the stream by (`InferChannelLayout`),
    /// which picks the downmix filter.
    pub stored_layout: String,
    /// The packets' time base.
    pub time_base: Rational,
}

/// What ffmpeg is asked to make of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioTarget {
    /// The output codec, which must have a native encoder.
    pub codec: AudioCodec,
    /// `-ab`, for codecs that take one.
    pub bit_rate: Option<u32>,
    /// `-ac`.
    pub channels: Option<u16>,
    /// `-ar`.
    pub sample_rate: Option<u32>,
    /// The downmix filters' settings when the job's arguments carry them
    /// (`-af`); none for audio-only HLS.
    pub down_mix: Option<AudioEncodingSettings>,
}

/// The transcode of one stream from one start.
pub struct AudioTranscode {
    source: AudioSource,
    target: AudioTarget,
    decoder: Box<dyn AudioDecoder>,
    /// The start, in samples of the source's rate.
    start: i64,
    /// Samples before the start are still being cut.
    cutting: bool,
    /// Places decoded audio from its packets' times.
    clock: SampleClock,
    /// Places it exactly, when set.
    grid: Option<SampleGrid>,
    chain: Chain,
}

impl fmt::Debug for AudioTranscode {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AudioTranscode")
            .field("source", &self.source)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// The steps after the decoder.
struct Chain {
    mixing: Mixing,
    output: AudioSpec,
    encoder: Box<dyn AudioEncoder>,
}

/// The steps between the decoder and the encoder, for one input layout.
struct Mixing {
    /// The decoded spec they take.
    input: AudioSpec,
    filters: Option<ChannelMixer>,
    /// swresample's stage: the rematrix and the resampler in its order.
    rematrix: Option<ChannelMixer>,
    resampler: Option<Resampler>,
    resample_first: bool,
}

impl AudioTranscode {
    /// A transcode of `source` to `target` from `start`, a sample position
    /// at the source's rate (`sample_position` of a time): where ffmpeg's
    /// `-ss` cuts, which counts from the file's start time (the probe's:
    /// before 0 for AAC's priming in Matroska, 0 in MP4, whose edit list
    /// hides it), so the requested start plus that.
    ///
    /// # Errors
    ///
    /// When there is no native decoder or encoder, or the mix is one
    /// ffmpeg refuses.
    pub fn try_new(
        source: AudioSource,
        target: AudioTarget,
        start: i64,
    ) -> Result<Self, AudioError> {
        let decoder = foxden_audio::open_decoder(&source.decoder)?;
        let chain = Chain::try_new(&source, &target)?;
        Ok(Self {
            start,
            clock: SampleClock::new(source.time_base, source.decoder.spec.sample_rate),
            source,
            target,
            decoder,
            cutting: true,
            grid: None,
            chain,
        })
    }

    /// The encoder's setup bytes for the container.
    #[must_use]
    pub fn extradata(&self) -> &[u8] {
        self.chain.encoder.extradata()
    }

    /// The encoder's priming frames, before output time 0.
    #[must_use]
    pub fn delay(&self) -> u32 {
        self.chain.encoder.delay()
    }

    /// The output's sample rate, the unit of the packets' times.
    #[must_use]
    pub fn output_rate(&self) -> u32 {
        self.chain.output.sample_rate
    }

    /// The output's sample rate and channels.
    #[must_use]
    pub fn output_spec(&self) -> AudioSpec {
        self.chain.output
    }

    /// Places decoded frames on `grid` (instead of ffmpeg's clock alone,
    /// which starts from wherever reading starts).
    pub fn set_grid(&mut self, grid: SampleGrid) {
        self.grid = Some(grid);
    }

    /// The packets ready after `packet`, one of the stream's in decode
    /// order.
    ///
    /// # Errors
    ///
    /// When the packet cannot be decoded, the mix is one ffmpeg refuses,
    /// or the encoder fails.
    pub fn push(&mut self, packet: &Packet) -> Result<Vec<EncodedFrame>, AudioError> {
        let pcm = self.decoder.decode(&packet.data)?;
        self.process(&pcm, packet.pts)
    }

    /// The rest after the last packet.
    ///
    /// # Errors
    ///
    /// As for `push`.
    pub fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let mut packets = Vec::new();
        if let Some(pcm) = self.decoder.finish()? {
            packets = self.process(&pcm, None)?;
        }
        packets.extend(self.chain.finish()?);
        Ok(packets)
    }

    /// Cuts what lies before the start off `pcm`, decoded from a packet
    /// at `pts`, and runs the rest through the chain.
    fn process(
        &mut self,
        pcm: &PcmBuffer,
        pts: Option<i64>,
    ) -> Result<Vec<EncodedFrame>, AudioError> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        if pcm.spec().sample_rate != self.source.decoder.spec.sample_rate {
            return Err(AudioError::InvalidData {
                codec: self.source.decoder.codec,
                reason: format!(
                    "decoded {:?}, probed {:?}",
                    pcm.spec(),
                    self.source.decoder.spec
                ),
            });
        }
        if pcm.spec() != self.chain.mixing.input {
            // The stream changed layout (AC3 from television switches
            // between 5.1 and 2.0): mixed again from the new one into
            // the same output, as ffmpeg reconfigures its filters.
            let packets = self
                .chain
                .adopt(&self.source, &self.target, pcm.spec().channels)?;
            let mut rest = self.process(pcm, pts)?;
            if packets.is_empty() {
                return Ok(rest);
            }
            let mut all = packets;
            all.append(&mut rest);
            return Ok(all);
        }
        let mut first = self.clock.place(pts, pcm.frame_count());
        if let Some(grid) = self.grid {
            first = self.on_grid(grid, first, pcm.frame_count());
        }
        if !self.cutting {
            return self.chain.run(pcm);
        }
        let skip = usize::try_from(self.start - first).unwrap_or(0);
        if skip >= pcm.frame_count() {
            return Ok(Vec::new());
        }
        self.cutting = false;
        self.chain.run(&frames_from(pcm, skip))
    }
}

impl AudioTranscode {
    /// `position` of a frame of `length` on `grid`, if it is off by no
    /// more than half the time base's unit.
    fn on_grid(&self, grid: SampleGrid, position: i64, length: usize) -> i64 {
        if i64::try_from(length).ok() != Some(grid.length) || grid.length <= 0 {
            return position;
        }
        let offset = position - grid.origin;
        let snapped =
            grid.origin + (offset + grid.length / 2).div_euclid(grid.length) * grid.length;
        let time_base = self.source.time_base;
        let unit =
            i64::from(self.source.decoder.spec.sample_rate) * time_base.num / time_base.den.max(1);
        if (snapped - position).abs() <= unit / 2 + 1 {
            snapped
        } else {
            position
        }
    }
}

impl Chain {
    fn try_new(source: &AudioSource, target: &AudioTarget) -> Result<Self, AudioError> {
        let decoded = source.decoder.spec;
        if source.layout.channel_count() != decoded.channels {
            return Err(AudioError::Config {
                codec: target.codec,
                reason: format!(
                    "layout {:?} for {} channels",
                    source.layout, decoded.channels
                ),
            });
        }
        let (mixing, output) = Mixing::try_new(
            decoded,
            source.layout,
            source.stored_layout.clone(),
            target,
            target.channels,
        )?;
        let encoder = foxden_audio::open_encoder(&EncoderConfig {
            codec: target.codec,
            spec: output,
            bit_rate: target.bit_rate,
            bits_per_sample: None,
        })?;
        Ok(Self {
            mixing,
            output,
            encoder,
        })
    }

    /// Takes audio of `channels` channels from now on, into the same
    /// output: what the old steps still hold is encoded first.
    fn adopt(
        &mut self,
        source: &AudioSource,
        target: &AudioTarget,
        channels: u16,
    ) -> Result<Vec<EncodedFrame>, AudioError> {
        let codec = source.decoder.codec;
        let layout =
            ChannelLayout::default_for(channels).ok_or_else(|| AudioError::InvalidData {
                codec,
                reason: format!("no layout for {channels} channels"),
            })?;
        let input = AudioSpec::new(source.decoder.spec.sample_rate, channels);
        let stored_layout =
            crate::down_mix_algorithm::guessed_layout(i32::from(channels)).to_owned();
        let (mixing, output) = Mixing::try_new(
            input,
            layout,
            stored_layout,
            target,
            Some(self.output.channels),
        )?;
        if output != self.output {
            return Err(AudioError::InvalidData {
                codec,
                reason: format!(
                    "decoded {input:?} mixes to {output:?}, not {:?}",
                    self.output
                ),
            });
        }
        let tail = self.mixing.finish();
        self.mixing = mixing;
        if tail.is_empty() {
            Ok(Vec::new())
        } else {
            self.encoder.encode(&tail)
        }
    }

    /// `pcm` through the mixing and the encoder.
    fn run(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        let pcm = self.mixing.run(pcm);
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        self.encoder.encode(&pcm)
    }

    /// What the resampler and the encoder still hold.
    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let mut packets = Vec::new();
        let tail = self.mixing.finish();
        if !tail.is_empty() {
            packets = self.encoder.encode(&tail)?;
        }
        packets.extend(self.encoder.finish()?);
        Ok(packets)
    }
}

impl Mixing {
    /// The steps from `input`, of `layout`, to `channels` (`-ac`, none
    /// to keep them), and the output they give.
    fn try_new(
        input: AudioSpec,
        layout: ChannelLayout,
        stored_layout: String,
        target: &AudioTarget,
        channels: Option<u16>,
    ) -> Result<(Self, AudioSpec), AudioError> {
        let decoded = input;
        let refused = |reason: String| AudioError::Config {
            codec: target.codec,
            reason,
        };
        let mix = AudioMix {
            input: layout,
            stored_layout,
            output_channels: channels,
        };
        let stages = mix
            .stages(target.down_mix.as_ref(), sample_type(target.codec))
            .ok_or_else(|| refused(format!("cannot mix {layout:?} to {channels:?}")))?;
        let output_rate = target.sample_rate.unwrap_or(decoded.sample_rate);
        if decoded.sample_rate > Resampler::MAX_RATE || output_rate > Resampler::MAX_RATE {
            return Err(refused(format!(
                "sample rate {} Hz above {} Hz",
                decoded.sample_rate.max(output_rate),
                Resampler::MAX_RATE
            )));
        }
        let mixed_channels = stages.filters.as_ref().map_or(decoded.channels, |filters| {
            u16::try_from(filters.output_channels()).unwrap_or(u16::MAX)
        });
        let output_channels = stages.output.channel_count();
        let resample_first = resample_first(
            mixed_channels,
            output_channels,
            decoded.sample_rate,
            output_rate,
        );
        let resampled_channels = if resample_first {
            mixed_channels
        } else {
            output_channels
        };
        let mixing = Self {
            input,
            filters: stages.filters,
            rematrix: stages.rematrix,
            resampler: Resampler::try_new(resampled_channels, decoded.sample_rate, output_rate),
            resample_first,
        };
        Ok((mixing, AudioSpec::new(output_rate, output_channels)))
    }

    /// `pcm` through the mixers and the resampler.
    fn run<'a>(&mut self, pcm: &'a PcmBuffer) -> Cow<'a, PcmBuffer> {
        let mut pcm = Cow::Borrowed(pcm);
        if let Some(filters) = &self.filters {
            pcm = Cow::Owned(filters.mix(&pcm));
        }
        if self.resample_first {
            if let Some(resampler) = self.resampler.as_mut() {
                pcm = Cow::Owned(resampler.process(&pcm));
            }
            if let Some(rematrix) = &self.rematrix {
                pcm = Cow::Owned(rematrix.mix(&pcm));
            }
        } else {
            if let Some(rematrix) = &self.rematrix {
                pcm = Cow::Owned(rematrix.mix(&pcm));
            }
            if let Some(resampler) = self.resampler.as_mut() {
                pcm = Cow::Owned(resampler.process(&pcm));
            }
        }
        pcm
    }

    /// What the resampler still holds, mixed; empty without one.
    fn finish(&mut self) -> PcmBuffer {
        let Some(resampler) = self.resampler.as_mut() else {
            return PcmBuffer::new(self.input);
        };
        let mut tail = resampler.finish();
        if self.resample_first
            && let Some(rematrix) = &self.rematrix
        {
            tail = rematrix.mix(&tail);
        }
        tail
    }
}

/// swresample's `resample_first`, with its integer channel ratio.
fn resample_first(
    input_channels: u16,
    output_channels: u16,
    input_rate: u32,
    output_rate: u32,
) -> bool {
    let channel_ratio = f64::from(output_channels / input_channels.max(1)) - 1.0;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "swresample compares in float"
    )]
    let rate_ratio = (f64::from(output_rate) as f32 / input_rate.max(1) as f32) - 1.0;
    channel_ratio < f64::from(rate_ratio)
}

/// The integer formats ffmpeg's encoders for these codecs take, which
/// decide swresample's normalisation.
fn sample_type(codec: AudioCodec) -> SampleType {
    match codec {
        AudioCodec::Pcm(
            PcmEncoding::F32Le | PcmEncoding::F32Be | PcmEncoding::F64Le | PcmEncoding::F64Be,
        ) => SampleType::Float,
        AudioCodec::Flac | AudioCodec::Alac | AudioCodec::Pcm(_) => SampleType::Integer,
        _ => SampleType::Float,
    }
}

/// A time in `time_base` as a sample position at `rate`, rounded.
#[must_use]
pub fn sample_position(time: i64, time_base: Rational, rate: u32) -> i64 {
    foxden_probe::rescale(time, time_base.num * i64::from(rate), time_base.den)
}

/// `pcm` without its first `skip` frames.
fn frames_from(pcm: &PcmBuffer, skip: usize) -> PcmBuffer {
    let channels = usize::from(pcm.spec().channels);
    PcmBuffer::from_interleaved(pcm.spec(), pcm.samples()[skip * channels..].to_vec())
}

#[cfg(test)]
mod tests {
    #[test]
    fn swresample_order() {
        // 5.1 to stereo at another rate: 2 / 6 is 0 in integers.
        assert!(super::resample_first(6, 2, 48_000, 44_100));
        // Stereo to 5.1, upsampled a little: rematrix first.
        assert!(!super::resample_first(2, 6, 44_100, 48_000));
        assert!(super::resample_first(2, 2, 44_100, 48_000));
    }
}
