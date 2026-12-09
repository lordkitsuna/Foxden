//! The decoder side of the codec conformance harness (ADR 0040): one
//! case is one audio stream of a clip. jf-probe demuxes it, a native
//! decoder decodes it, and the result is compared with jellyfin-ffmpeg's
//! decode of the same stream against the codec's `DecoderFloor`.
//!
//! This is offline tooling (tests and `cargo xtask codec-status`), so it
//! runs ffmpeg and reads files synchronously.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use jf_audio::AudioCodec;
use jf_audio::AudioDecoder;
use jf_audio::AudioError;
use jf_audio::AudioSpec;
use jf_audio::DecoderConfig;
use jf_audio::DecoderFloor;
use jf_audio::PcmBuffer;
use jf_audio::SignalComparison;
use jf_probe::StreamInfo;

use crate::remux_track;
use crate::source_demuxer::SourceDemuxer;

/// One audio stream to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceCase {
    pub clip: PathBuf,
    /// The ffprobe stream index.
    pub stream: usize,
    /// ffprobe's codec name.
    pub codec_name: String,
}

/// How a case went.
#[derive(Debug, Clone, PartialEq)]
pub enum CaseOutcome {
    Passed(SignalComparison),
    Failed {
        comparison: SignalComparison,
        reason: String,
    },
    /// No native decoder for the codec.
    Unsupported,
    /// The case could not be run (unreadable clip, decoder or ffmpeg
    /// failure).
    Error(String),
}

/// Opens the decoder under test for a stream.
pub type DecoderOpener = dyn Fn(&DecoderConfig) -> Result<Box<dyn AudioDecoder>, AudioError>;

impl ConformanceCase {
    /// Every audio stream of the clips in `folder` that jf-probe demuxes
    /// natively (Matroska, MP4), by file name and stream.
    #[must_use]
    pub fn in_folder(folder: &Path) -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut clips: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| SourceDemuxer::open(path).is_ok())
            .collect();
        clips.sort();
        let mut cases = Vec::new();
        for clip in clips {
            let Ok(probe) = jf_probe::probe_file(&clip) else {
                continue;
            };
            for stream in probe.streams {
                if stream.codec_type.as_deref() == Some("audio") {
                    cases.push(Self {
                        clip: clip.clone(),
                        stream: stream.index,
                        codec_name: stream.codec_name.unwrap_or_default(),
                    });
                }
            }
        }
        cases
    }

    /// Decodes the stream with `open`'s decoder and judges it against
    /// `ffmpeg`'s decode.
    #[must_use]
    pub fn run(&self, ffmpeg: &Path, open: &DecoderOpener) -> CaseOutcome {
        let Some(codec) = AudioCodec::from_ffmpeg_name(&self.codec_name) else {
            return CaseOutcome::Unsupported;
        };
        let config = match self.decoder_config(codec) {
            Ok(config) => config,
            Err(reason) => return CaseOutcome::Error(reason),
        };
        let mut decoder = match open(&config) {
            Ok(decoder) => decoder,
            Err(AudioError::Unsupported { .. }) => return CaseOutcome::Unsupported,
            Err(error) => return CaseOutcome::Error(error.to_string()),
        };
        let decoded = match self.decode(decoder.as_mut()) {
            Ok(decoded) => decoded,
            Err(reason) => return CaseOutcome::Error(reason),
        };
        let reference = match self.reference(ffmpeg) {
            Ok(reference) => reference,
            Err(reason) => return CaseOutcome::Error(reason),
        };
        let max_lag = jf_audio::max_lag(codec);
        match jf_audio::signal_compare::compare(&reference, &decoded, max_lag) {
            Ok(comparison) => match DecoderFloor::of(codec).shortfall(codec, &comparison) {
                None => CaseOutcome::Passed(comparison),
                Some(reason) => CaseOutcome::Failed { comparison, reason },
            },
            Err(error) => CaseOutcome::Error(error.to_string()),
        }
    }

    /// The stream as the probe and the demuxer describe it.
    fn decoder_config(&self, codec: AudioCodec) -> Result<DecoderConfig, String> {
        let probe = jf_probe::probe_file(&self.clip).map_err(|error| error.to_string())?;
        let info: &StreamInfo = probe
            .streams
            .iter()
            .find(|stream| stream.index == self.stream)
            .ok_or_else(|| format!("no stream {}", self.stream))?;
        let sample_rate: u32 = info
            .sample_rate
            .as_deref()
            .and_then(|rate| rate.parse().ok())
            .ok_or("no sample rate")?;
        let channels = info
            .channels
            .and_then(|channels| u16::try_from(channels).ok())
            .ok_or("no channel count")?;
        let demuxer = SourceDemuxer::open(&self.clip).map_err(|error| error.to_string())?;
        let private = demuxer
            .streams()
            .iter()
            .find(|stream| stream.index == self.stream)
            .map(|stream| stream.codec_private.clone())
            .unwrap_or_default();
        // MP4 keeps AAC's AudioSpecificConfig inside `esds` in the sample
        // entry; Matroska stores it bare.
        let extradata = if codec == AudioCodec::Aac && !demuxer.is_matroska() {
            remux_track::entry_config(&private)
        } else {
            private
        };
        Ok(DecoderConfig {
            codec,
            spec: AudioSpec::new(sample_rate, channels),
            extradata,
        })
    }

    /// Every packet of the stream through `decoder`, then what it holds.
    fn decode(&self, decoder: &mut dyn AudioDecoder) -> Result<PcmBuffer, String> {
        let mut demuxer = SourceDemuxer::open(&self.clip).map_err(|error| error.to_string())?;
        demuxer.select_streams(&[self.stream]);
        let mut decoded: Option<PcmBuffer> = None;
        while let Some(packet) = demuxer.next_packet().map_err(|error| error.to_string())? {
            if packet.stream_index != self.stream {
                continue;
            }
            let pcm = decoder
                .decode(&packet.data)
                .map_err(|error| error.to_string())?;
            add(&mut decoded, &pcm)?;
        }
        if let Some(pcm) = decoder.finish().map_err(|error| error.to_string())? {
            add(&mut decoded, &pcm)?;
        }
        decoded.ok_or_else(|| "the decoder gave no samples".to_owned())
    }

    /// jellyfin-ffmpeg's decode of the stream, as 32-bit float.
    fn reference(&self, ffmpeg: &Path) -> Result<PcmBuffer, String> {
        let codec = AudioCodec::from_ffmpeg_name(&self.codec_name);
        ffmpeg_decode(ffmpeg, &self.clip, &format!("0:{}", self.stream), codec)
    }
}

/// jellyfin-ffmpeg's decode of the `map` stream of `input` (`0:1`,
/// `0:a:0`), as 32-bit float, with `jf_audio::reference_decoder` for
/// `codec` where it names one.
///
/// # Errors
///
/// When ffmpeg cannot be run, fails, or writes no float WAV.
pub fn ffmpeg_decode(
    ffmpeg: &Path,
    input: &Path,
    map: &str,
    codec: Option<AudioCodec>,
) -> Result<PcmBuffer, String> {
    let mut command = Command::new(ffmpeg);
    command.args(["-v", "error", "-nostdin"]);
    if let Some(decoder) = codec.and_then(jf_audio::reference_decoder) {
        command.args(["-c:a", decoder]);
    }
    let output = command
        .arg("-i")
        .arg(input)
        .args(["-map", map])
        .args([
            "-c:a",
            "pcm_f32le",
            "-fflags",
            "+bitexact",
            "-f",
            "wav",
            "-",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run ffmpeg: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    jf_audio::read_float_wav(&output.stdout).map_err(|error| error.to_string())
}

/// Appends `pcm` to what was decoded so far, unless it is empty.
fn add(decoded: &mut Option<PcmBuffer>, pcm: &PcmBuffer) -> Result<(), String> {
    if pcm.is_empty() {
        return Ok(());
    }
    match decoded {
        None => *decoded = Some(pcm.clone()),
        Some(so_far) if so_far.spec() == pcm.spec() => so_far.append(pcm),
        Some(so_far) => {
            return Err(format!(
                "the shape changed mid-stream: {:?} then {:?}",
                so_far.spec(),
                pcm.spec()
            ));
        }
    }
    Ok(())
}
