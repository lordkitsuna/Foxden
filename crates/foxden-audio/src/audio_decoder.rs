//! `AudioDecoder`: the trait every native decoder sits behind (docs/architecture.md
//! section 3.2), so replacing a codec crate touches one module.

use crate::audio_codec::AudioCodec;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// What a decoder is opened with: the stream as the demuxer describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct DecoderConfig {
    pub codec: AudioCodec,
    /// Rate and channels from the container; the decoded audio may differ
    /// (each `PcmBuffer` carries its own), as with AAC's SBR.
    pub spec: AudioSpec,
    /// The codec's setup bytes from the container (Matroska
    /// `CodecPrivate`, the MP4 sample entry's decoder configuration).
    pub extradata: Vec<u8>,
}

/// Turns a stream's packets into samples, one packet at a time, in
/// decode order.
pub trait AudioDecoder: Send {
    fn codec(&self) -> AudioCodec;

    /// The samples of one packet; empty while the decoder is still
    /// filling up (codecs with lookahead).
    ///
    /// # Errors
    ///
    /// When the packet cannot be decoded.
    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError>;

    /// What the decoder still holds after the last packet.
    ///
    /// # Errors
    ///
    /// When the held data cannot be decoded.
    fn finish(&mut self) -> Result<Option<PcmBuffer>, AudioError> {
        Ok(None)
    }
}
