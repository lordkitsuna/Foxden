//! Decode times for a stream whose container stores presentation times
//! only (Matroska), as ffmpeg guesses them: each frame decodes at the
//! presentation time of the frame `depth` places earlier in presentation
//! order, where `depth` is how far frames are reordered.

/// How many places frames move between decode order (`pts` as stored) and
/// presentation order: the largest distance a frame is shown before its
/// decode position.
#[must_use]
pub fn reorder_depth(pts: &[i64]) -> usize {
    let mut order: Vec<usize> = (0..pts.len()).collect();
    order.sort_by_key(|index| (pts[*index], *index));
    let mut depth = 0;
    for (rank, index) in order.iter().enumerate() {
        depth = depth.max(index.saturating_sub(rank));
    }
    depth
}

/// Decode times for frames in decode order: the presentation times sorted
/// and delayed by `depth` frames, the first `depth` frames stepping back
/// from the earliest by `frame_duration` (ffmpeg leaves them unknown).
#[must_use]
pub fn decode_times(pts: &[i64], depth: usize, frame_duration: i64) -> Vec<i64> {
    let mut sorted = pts.to_vec();
    sorted.sort_unstable();
    let Some(first) = sorted.first().copied() else {
        return Vec::new();
    };
    let mut times = Vec::with_capacity(pts.len());
    for index in 0..pts.len() {
        times.push(match index.checked_sub(depth) {
            Some(earlier) => sorted[earlier],
            None => {
                let steps = i64::try_from(depth - index).unwrap_or(i64::MAX);
                first - steps.saturating_mul(frame_duration)
            }
        });
    }
    times
}

#[cfg(test)]
mod tests {
    use super::decode_times;
    use super::reorder_depth;

    /// `h264_aac_subs.mkv`'s first frames (milliseconds) and the decode
    /// times ffprobe gives them.
    #[test]
    fn two_b_frames_as_ffmpeg_guesses() {
        let pts = [0, 167, 83, 42, 125, 333, 250, 208, 292];
        assert_eq!(reorder_depth(&pts), 2);
        let times = decode_times(&pts, 2, 42);
        assert_eq!(times, [-84, -42, 0, 42, 83, 125, 167, 208, 250]);
        for (time, shown) in times.iter().zip(pts) {
            assert!(*time <= shown, "decode {time} after presentation {shown}");
        }
    }

    #[test]
    fn no_reordering() {
        let pts = [0, 40, 80];
        assert_eq!(reorder_depth(&pts), 0);
        assert_eq!(decode_times(&pts, 0, 40), [0, 40, 80]);
        assert!(
            decode_times(&[], 0, 40).is_empty(),
            "nothing in, nothing out"
        );
    }
}
