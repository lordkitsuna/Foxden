//! `PcmBuffer`: decoded audio, interleaved 32-bit float.

use crate::audio_spec::AudioSpec;

/// Interleaved `f32` samples, one frame holding one sample per channel.
///
/// Integer samples convert as ffmpeg converts them to `flt`: a `bits`-bit
/// sample `x` becomes `x / 2^(bits - 1)` (unsigned 8-bit is first moved to
/// signed), so a lossless decoder's output is bit-exact with
/// jellyfin-ffmpeg's `-f f32le` decode of the same stream.
#[derive(Debug, Clone, PartialEq)]
pub struct PcmBuffer {
    spec: AudioSpec,
    samples: Vec<f32>,
}

impl PcmBuffer {
    /// An empty buffer.
    #[must_use]
    pub fn new(spec: AudioSpec) -> Self {
        Self {
            spec,
            samples: Vec::new(),
        }
    }

    /// A buffer over interleaved `samples`.
    ///
    /// # Panics
    ///
    /// When `spec` has no channels or `samples` is not whole frames: a
    /// decoder that produces either is broken.
    #[must_use]
    pub fn from_interleaved(spec: AudioSpec, samples: Vec<f32>) -> Self {
        let channels = usize::from(spec.channels);
        assert!(
            channels > 0 && samples.len().is_multiple_of(channels),
            "{} samples are not whole frames of {channels} channels",
            samples.len()
        );
        Self { spec, samples }
    }

    /// A buffer from little-endian `f32` bytes, as `ffmpeg -f f32le`
    /// writes them; a trailing partial frame is dropped.
    #[must_use]
    pub fn from_f32le_bytes(spec: AudioSpec, bytes: &[u8]) -> Self {
        let frame_bytes = 4 * usize::from(spec.channels.max(1));
        let whole = bytes.len() - bytes.len() % frame_bytes;
        let mut samples = Vec::with_capacity(whole / 4);
        let (words, _) = bytes[..whole].as_chunks::<4>();
        for word in words {
            samples.push(f32::from_le_bytes(*word));
        }
        Self::from_interleaved(spec, samples)
    }

    #[must_use]
    pub fn spec(&self) -> AudioSpec {
        self.spec
    }

    /// The interleaved samples.
    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// The number of frames.
    #[must_use]
    pub fn frame_count(&self) -> usize {
        self.samples.len() / usize::from(self.spec.channels.max(1))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// One sample: `frame` of `channel`.
    #[must_use]
    pub fn sample(&self, frame: usize, channel: usize) -> f32 {
        self.samples[frame * usize::from(self.spec.channels) + channel]
    }

    /// Adds `other`'s frames at the end.
    ///
    /// # Panics
    ///
    /// When the two differ in rate or channels: joining them is a bug.
    pub fn append(&mut self, other: &Self) {
        assert_eq!(
            self.spec, other.spec,
            "appended audio must have the same shape"
        );
        self.samples.extend_from_slice(&other.samples);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_f32le_bytes() {
        let spec = AudioSpec::new(48000, 2);
        let mut bytes = Vec::new();
        for value in [0.5_f32, -0.25, 1.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&[1, 2, 3]);
        let buffer = PcmBuffer::from_f32le_bytes(spec, &bytes);
        assert_eq!(buffer.frame_count(), 2);
        assert_eq!(buffer.sample(1, 0), 1.0);
        assert_eq!(buffer.sample(0, 1), -0.25);
    }

    #[test]
    fn appends_frames() {
        let spec = AudioSpec::new(8000, 1);
        let mut buffer = PcmBuffer::new(spec);
        assert!(buffer.is_empty(), "new buffer");
        buffer.append(&PcmBuffer::from_interleaved(spec, vec![0.1, 0.2]));
        buffer.append(&PcmBuffer::from_interleaved(spec, vec![0.3]));
        assert_eq!(buffer.samples(), &[0.1, 0.2, 0.3]);
    }

    #[test]
    #[should_panic(expected = "not whole frames")]
    fn refuses_partial_frames() {
        let _ = PcmBuffer::from_interleaved(AudioSpec::new(8000, 2), vec![0.0; 3]);
    }
}
