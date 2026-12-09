//! WAV files for the harness: reading the float WAV jellyfin-ffmpeg
//! writes to a pipe (`-c:a pcm_f32le -f wav -`), its reference decode,
//! where the `fmt ` chunk gives the shape and everything after the
//! `data` chunk's header is samples (a pipe cannot go back to fill in
//! the sizes); and writing little-endian PCM for jellyfin-ffmpeg to read.

use crate::audio_codec::AudioCodec;
use crate::audio_codec::PcmEncoding;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// The samples of a 32-bit float WAV file.
///
/// # Errors
///
/// `AudioError::InvalidData` when it is not a RIFF/WAVE file with a
/// 32-bit `fmt ` chunk before its `data`.
pub fn read_float_wav(bytes: &[u8]) -> Result<PcmBuffer, AudioError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(invalid("not a RIFF/WAVE file"));
    }
    let mut spec = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        let body = at + 8;
        if id == b"data" {
            let spec = spec.ok_or_else(|| invalid("data before fmt"))?;
            return Ok(PcmBuffer::from_f32le_bytes(spec, &bytes[body..]));
        }
        let size = usize::try_from(size).map_err(|_| invalid("chunk too large"))?;
        if id == b"fmt " {
            spec = Some(read_format(
                bytes
                    .get(body..body + size)
                    .ok_or_else(|| invalid("short fmt chunk"))?,
            )?);
        }
        at = body + size + size % 2;
    }
    Err(invalid("no data chunk"))
}

/// The shape a `fmt ` chunk describes, if its samples are 32 bits.
fn read_format(chunk: &[u8]) -> Result<AudioSpec, AudioError> {
    if chunk.len() < 16 {
        return Err(invalid("short fmt chunk"));
    }
    let channels = u16::from_le_bytes([chunk[2], chunk[3]]);
    let sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
    let bits = u16::from_le_bytes([chunk[14], chunk[15]]);
    if bits != 32 || channels == 0 {
        return Err(invalid("not 32-bit samples"));
    }
    Ok(AudioSpec::new(sample_rate, channels))
}

/// How the samples of a written WAV file are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavSamples {
    /// Little-endian signed integers of this many bits (unsigned for 8).
    Integer { bits: u16 },
    /// Little-endian 32-bit floats.
    Float,
}

/// A WAV file holding `data`, samples already in `samples`' layout.
#[must_use]
pub fn write_wav(spec: AudioSpec, samples: WavSamples, data: &[u8]) -> Vec<u8> {
    let (format_tag, bits) = match samples {
        WavSamples::Integer { bits } => (1_u16, bits),
        WavSamples::Float => (3, 32),
    };
    let block_align = spec.channels * (bits / 8);
    let data_size = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(44 + data.len());
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&data_size.saturating_add(36).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\x00\x00\x00");
    bytes.extend_from_slice(&format_tag.to_le_bytes());
    bytes.extend_from_slice(&spec.channels.to_le_bytes());
    bytes.extend_from_slice(&spec.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(spec.sample_rate * u32::from(block_align)).to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_size.to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// `pcm` as a 32-bit float WAV file.
#[must_use]
pub fn write_float_wav(pcm: &PcmBuffer) -> Vec<u8> {
    let mut data = Vec::with_capacity(pcm.samples().len() * 4);
    for sample in pcm.samples() {
        data.extend_from_slice(&sample.to_le_bytes());
    }
    write_wav(pcm.spec(), WavSamples::Float, &data)
}

fn invalid(reason: &str) -> AudioError {
    AudioError::InvalidData {
        codec: AudioCodec::Pcm(PcmEncoding::F32Le),
        reason: format!("WAV: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A float WAV as ffmpeg pipes it: unknown sizes, a LIST chunk first.
    fn piped_wav(channels: u16, samples: &[f32]) -> Vec<u8> {
        let mut bytes = b"RIFF\xff\xff\xff\xffWAVE".to_vec();
        bytes.extend_from_slice(b"LIST\x03\x00\x00\x00abc\x00");
        bytes.extend_from_slice(b"fmt \x10\x00\x00\x00");
        bytes.extend_from_slice(&3_u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&44_100_u32.to_le_bytes());
        bytes.extend_from_slice(&(44_100 * 4 * u32::from(channels)).to_le_bytes());
        bytes.extend_from_slice(&(4 * channels).to_le_bytes());
        bytes.extend_from_slice(&32_u16.to_le_bytes());
        bytes.extend_from_slice(b"data\xff\xff\xff\xff");
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn reads_a_piped_wav() {
        let buffer = read_float_wav(&piped_wav(2, &[0.5, -0.5, 0.25, 0.0])).expect("WAV");
        assert_eq!(buffer.spec(), AudioSpec::new(44_100, 2));
        assert_eq!(buffer.samples(), &[0.5, -0.5, 0.25, 0.0]);
    }

    #[test]
    fn written_float_wav_reads_back() {
        let pcm = PcmBuffer::from_interleaved(AudioSpec::new(48_000, 3), vec![0.5, -1.0, 0.0]);
        let bytes = write_float_wav(&pcm);
        assert_eq!(bytes.len(), 44 + 12);
        assert_eq!(read_float_wav(&bytes).expect("WAV"), pcm);
    }

    #[test]
    fn refuses_what_is_not_float_wav() {
        assert!(read_float_wav(b"OggS").is_err(), "not RIFF");
        let mut sixteen = piped_wav(1, &[]);
        let bits = sixteen.len() - 10;
        sixteen[bits] = 16;
        assert!(read_float_wav(&sixteen).is_err(), "16-bit");
    }
}
