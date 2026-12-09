//! Channel orders: our decoders hand out channels in ffmpeg's order for
//! the stream's layout, which is how the harness compares them.

/// Vorbis and Opus (family 1) channels in the order jellyfin-ffmpeg puts
/// them, from the Vorbis order the decoders give (ffmpeg's
/// `ff_vorbis_channel_layout_offsets`): output channel `i` is input
/// channel `offsets[i]`.
pub fn vorbis_offsets(channels: usize) -> Option<&'static [usize]> {
    const OFFSETS: [&[usize]; 6] = [
        &[0, 2, 1],
        &[0, 1, 2, 3],
        &[0, 2, 1, 3, 4],
        &[0, 2, 1, 5, 3, 4],
        &[0, 2, 1, 6, 5, 3, 4],
        &[0, 2, 1, 7, 5, 6, 3, 4],
    ];
    OFFSETS.get(channels.checked_sub(3)?).copied()
}

/// Reorders interleaved `samples` of `offsets.len()` channels.
pub fn reorder(samples: &mut [f32], offsets: &[usize]) {
    let mut frame = vec![0.0; offsets.len()];
    for chunk in samples.chunks_exact_mut(offsets.len()) {
        frame.copy_from_slice(chunk);
        for (output, input) in chunk.iter_mut().zip(offsets) {
            *output = frame[*input];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vorbis_51_in_ffmpegs_order() {
        // Vorbis order: FL, FC, FR, RL, RR, LFE.
        let mut samples = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        reorder(&mut samples, vorbis_offsets(6).expect("5.1"));
        // ffmpeg's: FL, FR, FC, LFE, BL, BR.
        assert_eq!(samples, [1.0, 3.0, 2.0, 6.0, 4.0, 5.0]);
        assert_eq!(vorbis_offsets(2), None);
    }
}
