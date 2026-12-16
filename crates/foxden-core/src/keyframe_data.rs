//! `KeyframeData`: where a video's keyframes are, for HLS segment planning
//! (Jellyfin's `Jellyfin.MediaEncoding.Keyframes.KeyframeData`).

/// A file's duration and the presentation times of its first video
/// track's keyframes, in ticks (100 ns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyframeData {
    pub total_duration_ticks: i64,
    /// Ascending, distinct, none negative or past the duration.
    pub keyframe_ticks: Vec<i64>,
}

impl KeyframeData {
    /// The keyframes of a file lasting `total_duration_ticks`, sorted, with
    /// duplicates and times outside the file dropped; `None` when the
    /// duration is unknown or no keyframe is left.
    #[must_use]
    pub fn new(total_duration_ticks: i64, mut keyframe_ticks: Vec<i64>) -> Option<Self> {
        if total_duration_ticks <= 0 {
            return None;
        }
        keyframe_ticks.retain(|ticks| (0..=total_duration_ticks).contains(ticks));
        keyframe_ticks.sort_unstable();
        keyframe_ticks.dedup();
        if keyframe_ticks.is_empty() {
            return None;
        }
        Some(Self {
            total_duration_ticks,
            keyframe_ticks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::KeyframeData;

    #[test]
    fn keyframes_are_sorted_and_kept_inside_the_file() {
        let data = KeyframeData::new(100, vec![50, -1, 0, 50, 101, 100, 20]).expect("keyframes");
        assert_eq!(data.keyframe_ticks, [0, 20, 50, 100]);
        assert_eq!(data.total_duration_ticks, 100);
    }

    #[test]
    fn nothing_without_a_duration_or_keyframes() {
        assert_eq!(KeyframeData::new(0, vec![0]), None);
        assert_eq!(KeyframeData::new(100, vec![200]), None);
        assert_eq!(KeyframeData::new(100, Vec::new()), None);
    }
}
