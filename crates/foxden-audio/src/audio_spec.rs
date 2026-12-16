//! `AudioSpec`: the shape of decoded audio.

/// Sample rate and channel count of a stream of samples. Channels are in
/// ffmpeg's order for the stream's layout (front left, front right,
/// centre, LFE, ... for 5.1), which is how jellyfin-ffmpeg's decoders
/// hand them out and so how the harness compares them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioSpec {
    /// Frames per second.
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioSpec {
    #[must_use]
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
        }
    }
}
