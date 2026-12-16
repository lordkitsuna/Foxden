//! `SegmentPlan`: the lengths of an HLS stream's segments (Jellyfin's
//! `DynamicHlsPlaylistGenerator.ComputeSegments` and
//! `ComputeEqualLengthSegments`).

use foxden_core::KeyframeData;

/// Ticks (100 ns) per millisecond.
const TICKS_PER_MILLISECOND: i64 = 10_000;
/// Ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// Each segment's length in ticks, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentPlan {
    lengths: Vec<i64>,
}

impl SegmentPlan {
    /// Segments cut at keyframes, for a copied video: each cut is the first
    /// keyframe at or after the next multiple of the desired length (the
    /// grid does not move with the cuts), and the last segment runs to the
    /// end of the file.
    #[must_use]
    pub fn from_keyframes(keyframes: &KeyframeData, desired_segment_length_ms: i32) -> Self {
        let desired = i64::from(desired_segment_length_ms) * TICKS_PER_MILLISECOND;
        let mut lengths = Vec::new();
        let mut last_keyframe = 0;
        let mut desired_cut = desired;
        for keyframe in &keyframes.keyframe_ticks {
            if *keyframe >= desired_cut {
                lengths.push(keyframe - last_keyframe);
                last_keyframe = *keyframe;
                desired_cut += desired;
            }
        }
        lengths.push(keyframes.total_duration_ticks - last_keyframe);
        Self { lengths }
    }

    /// Segments of the desired length, the last one shorter; `None` when
    /// the length or the duration is zero (Jellyfin throws).
    #[must_use]
    pub fn equal_lengths(desired_segment_length_ms: i32, total_runtime_ticks: i64) -> Option<Self> {
        let desired = i64::from(desired_segment_length_ms) * TICKS_PER_MILLISECOND;
        if desired <= 0 || total_runtime_ticks <= 0 {
            return None;
        }
        let whole = usize::try_from(total_runtime_ticks / desired).ok()?;
        let mut lengths = vec![desired; whole];
        let remaining = total_runtime_ticks % desired;
        if remaining != 0 {
            lengths.push(remaining);
        }
        Some(Self { lengths })
    }

    /// Each segment's length in ticks.
    #[must_use]
    pub fn lengths(&self) -> &[i64] {
        &self.lengths
    }

    /// Each segment's length in seconds (`TimeSpan.TotalSeconds`).
    #[must_use]
    pub fn seconds(&self) -> Vec<f64> {
        let mut seconds = Vec::with_capacity(self.lengths.len());
        for length in &self.lengths {
            seconds.push(ticks_to_seconds(*length));
        }
        seconds
    }
}

/// Ticks as seconds, as `TimeSpan.TotalSeconds` divides them.
#[must_use]
pub fn ticks_to_seconds(ticks: i64) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "TimeSpan.TotalSeconds does the same"
    )]
    let seconds = ticks as f64 / TICKS_PER_SECOND as f64;
    seconds
}

/// The segment length in milliseconds for a stream: `segment_length_seconds`,
/// stretched for a fractional frame rate (23.976) when the video is
/// encoded, so a segment holds whole frames at the rounded-up rate
/// (`GetVariantPlaylistInternal`).
#[must_use]
pub fn segment_length_ms(
    segment_length_seconds: i32,
    target_frame_rate: Option<f64>,
    copies_video: bool,
) -> i32 {
    let length = segment_length_seconds.saturating_mul(1000);
    // Jellyfin keeps the frame rate as a float: 23.976 becomes 23.9759998...
    #[expect(clippy::cast_possible_truncation, reason = "Jellyfin narrows to float")]
    let fps = f64::from(target_frame_rate.unwrap_or(0.0) as f32);
    if copies_video || (fps - (fps + 0.001).floor()).abs() <= 0.001 {
        return length;
    }
    let stretched = (f64::from(length) * (fps.ceil() / fps)).ceil();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a segment length in milliseconds fits"
    )]
    let stretched = stretched as i32;
    stretched
}

#[cfg(test)]
mod tests {
    use foxden_core::KeyframeData;

    use super::SegmentPlan;

    fn ms(value: i64) -> i64 {
        value * 10_000
    }

    /// Jellyfin's `KeyframeData` without our normalising (its tests build
    /// it directly).
    fn keyframes(total_ms: i64, keyframes_ms: &[i64]) -> KeyframeData {
        KeyframeData {
            total_duration_ticks: ms(total_ms),
            keyframe_ticks: keyframes_ms.iter().map(|value| ms(*value)).collect(),
        }
    }

    // DynamicHlsPlaylistGeneratorTests.ComputeSegments_Valid_Success.
    #[test]
    fn segments_cut_at_keyframes() {
        let cases: [(KeyframeData, i32, &[f64]); 4] = [
            (
                keyframes(35000, &[0, 10427, 20854, 31240]),
                6000,
                &[10.427, 10.427, 10.386, 3.760],
            ),
            (
                keyframes(10000, &[0, 1000, 2000, 3000, 4000, 5000]),
                2000,
                &[2.0, 2.0, 6.0],
            ),
            (keyframes(10000, &[0]), 6000, &[10.0]),
            (keyframes(10000, &[]), 6000, &[10.0]),
        ];
        for (data, desired, expected) in cases {
            let plan = SegmentPlan::from_keyframes(&data, desired);
            assert_eq!(plan.seconds(), expected, "{data:?} at {desired} ms");
        }
    }

    // ComputeEqualLengthSegments_Valid_Success and _Invalid.
    #[test]
    fn equal_segments() {
        let cases: [(i32, i64, &[f64]); 5] = [
            (6000, 13000, &[6.0, 6.0, 1.0]),
            (3000, 15000, &[3.0, 3.0, 3.0, 3.0, 3.0]),
            (6000, 25000, &[6.0, 6.0, 6.0, 6.0, 1.0]),
            (6000, 20123, &[6.0, 6.0, 6.0, 2.123]),
            (6000, 1234, &[1.234]),
        ];
        for (desired, total, expected) in cases {
            let plan = SegmentPlan::equal_lengths(desired, ms(total)).expect("a plan");
            assert_eq!(plan.seconds(), expected, "{total} ms at {desired} ms");
        }
        assert_eq!(SegmentPlan::equal_lengths(0, 1_000_000), None);
        assert_eq!(SegmentPlan::equal_lengths(1000, 0), None);
    }

    #[test]
    fn fractional_frame_rates_stretch_encoded_segments() {
        assert_eq!(super::segment_length_ms(6, Some(23.976), false), 6007);
        assert_eq!(super::segment_length_ms(6, Some(29.97), false), 6007);
        assert_eq!(
            super::segment_length_ms(6, Some(23.976), true),
            6000,
            "copied video"
        );
        assert_eq!(
            super::segment_length_ms(6, Some(25.0), false),
            6000,
            "whole rate"
        );
        assert_eq!(
            super::segment_length_ms(6, None, false),
            6000,
            "unknown rate"
        );
    }
}
