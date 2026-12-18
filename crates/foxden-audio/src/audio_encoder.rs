//! `AudioEncoder`: the trait every native encoder sits behind (docs/architecture.md
//! section 3.2).

use crate::audio_codec::AudioCodec;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// What an encoder is opened with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    pub codec: AudioCodec,
    /// The shape of the samples it is given, which it keeps.
    pub spec: AudioSpec,
    /// Target bits per second for lossy codecs; `None` for the codec's
    /// default or a lossless codec.
    pub bit_rate: Option<u32>,
    /// Bits per sample for lossless codecs that store integers (FLAC:
    /// 16 or 24); `None` for the codec's default.
    pub bits_per_sample: Option<u32>,
}

/// One packet an encoder made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    /// Presentation time in frames at the input's rate; the first input
    /// frame is at `0`, so priming samples come before it.
    pub pts: i64,
    /// How many frames it decodes to.
    pub duration: u32,
}

/// Turns samples into packets.
pub trait AudioEncoder: Send {
    fn codec(&self) -> AudioCodec;

    /// The codec's setup bytes for the container (empty when it has none).
    fn extradata(&self) -> &[u8];

    /// Priming frames a decoder outputs before the first input frame.
    fn delay(&self) -> u32;

    /// The packets complete after taking `pcm`; it keeps the rest.
    ///
    /// # Errors
    ///
    /// When `pcm`'s shape is not the one the encoder was opened with, or
    /// the codec library fails.
    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError>;

    /// The remaining packets after the last samples.
    ///
    /// # Errors
    ///
    /// When the codec library fails.
    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError>;
}
