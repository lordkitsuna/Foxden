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

/// ffmpeg's channel mask bits (`AV_CH_*` positions) a DTS core's channels
/// take, by its AMODE, in the core's order (centre first): ffmpeg's `dca`
/// decoder lays them out in mask order.
fn dts_positions(amode: u8) -> Option<&'static [u8]> {
    const FRONT_LEFT: u8 = 0;
    const FRONT_RIGHT: u8 = 1;
    const FRONT_CENTRE: u8 = 2;
    const BACK_CENTRE: u8 = 8;
    const SIDE_LEFT: u8 = 9;
    const SIDE_RIGHT: u8 = 10;
    let positions: &'static [u8] = match amode {
        0 => &[FRONT_CENTRE],
        1..=4 => &[FRONT_LEFT, FRONT_RIGHT],
        5 => &[FRONT_CENTRE, FRONT_LEFT, FRONT_RIGHT],
        6 => &[FRONT_LEFT, FRONT_RIGHT, BACK_CENTRE],
        7 => &[FRONT_CENTRE, FRONT_LEFT, FRONT_RIGHT, BACK_CENTRE],
        8 => &[FRONT_LEFT, FRONT_RIGHT, SIDE_LEFT, SIDE_RIGHT],
        9 => &[FRONT_CENTRE, FRONT_LEFT, FRONT_RIGHT, SIDE_LEFT, SIDE_RIGHT],
        _ => return None,
    };
    Some(positions)
}

/// Offsets putting a DTS core's channels (`amode`, then the LFE when
/// `lfe`) in ffmpeg's order: output channel `i` is input channel
/// `offsets[i]`.
#[must_use]
pub fn dts_offsets(amode: u8, lfe: bool) -> Option<Vec<usize>> {
    const LOW_FREQUENCY: u8 = 3;
    let mut positions = dts_positions(amode)?.to_vec();
    if lfe {
        positions.push(LOW_FREQUENCY);
    }
    let mut offsets: Vec<usize> = (0..positions.len()).collect();
    offsets.sort_by_key(|index| positions[*index]);
    Some(offsets)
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

    #[test]
    fn dts_51_in_ffmpegs_order() {
        // Core order C, L, R, SL, SR, then LFE; ffmpeg's FL, FR, FC, LFE, SL, SR.
        assert_eq!(dts_offsets(9, true), Some(vec![1, 2, 0, 5, 3, 4]));
        assert_eq!(dts_offsets(2, false), Some(vec![0, 1]));
        assert_eq!(dts_offsets(5, false), Some(vec![1, 2, 0]));
        assert_eq!(dts_offsets(12, false), None);
    }
}
