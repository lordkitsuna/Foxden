//! `SamplePoint`: which picture stands for each stretch of a video, for
//! trickplay thumbnails and chapter images (ADR 0062).
//!
//! Jellyfin decodes the whole file and keeps one picture per interval
//! (ffmpeg's `fps` filter). Here a thumbnail stands for its interval
//! (`SampleWindow`), and any picture inside it serves: a keyframe in the
//! window is decoded alone, which is all a seek preview needs; only a
//! window without one decodes from the keyframe before it.

use crate::remux_track::TICKS_PER_SECOND;

/// The stretch of the video one thumbnail stands for, in ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleWindow {
    pub start: i64,
    pub end: i64,
}

/// What to decode for one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplePoint {
    /// The keyframe decoding starts at, in ticks.
    pub keyframe: i64,
    /// The first picture shown at or after this time is the sample; at
    /// `keyframe` itself, the keyframe is decoded alone.
    pub shown_at: i64,
}

impl SamplePoint {
    /// Whether only the keyframe is decoded.
    #[must_use]
    pub const fn keyframe_only(&self) -> bool {
        self.keyframe == self.shown_at
    }
}

/// A thumbnail's size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThumbnailSize {
    pub width: u32,
    pub height: u32,
}

/// A sampled picture at one size, 8-bit RGB rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbFrame {
    pub width: u32,
    pub height: u32,
    /// `width * height * 3` bytes.
    pub pixels: Vec<u8>,
}

/// The pictures at one sample point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampledPoint {
    /// The point's position in the points asked for.
    pub position: usize,
    /// One picture per size asked for.
    pub frames: Vec<RgbFrame>,
}

/// The windows of a video lasting `duration_ticks` with a thumbnail every
/// `interval_ms` (at least one millisecond): as many as ffmpeg's `fps`
/// filter keeps pictures, the duration over the interval rounded (half
/// up), at least one for a video with a duration.
#[must_use]
pub fn windows(duration_ticks: i64, interval_ms: i32) -> Vec<SampleWindow> {
    let interval = i64::from(interval_ms.max(1)) * (TICKS_PER_SECOND / 1000);
    if duration_ticks <= 0 {
        return Vec::new();
    }
    let count = ((duration_ticks + interval / 2) / interval).max(1);
    let mut windows = Vec::new();
    for position in 0..count {
        let start = position * interval;
        windows.push(SampleWindow {
            start,
            end: start + interval,
        });
    }
    windows
}

/// The sample point of each window, given the video's keyframes (ticks,
/// ascending): the window's first keyframe, else the last keyframe before
/// it and the window's start. Without keyframes, decoding starts at the
/// file's start.
#[must_use]
pub fn sample_points(windows: &[SampleWindow], keyframes: &[i64]) -> Vec<SamplePoint> {
    let mut points = Vec::with_capacity(windows.len());
    for window in windows {
        // The first keyframe at or after the window's start.
        let next = keyframes.partition_point(|&keyframe| keyframe < window.start);
        let point = match keyframes.get(next) {
            Some(&keyframe) if keyframe < window.end => SamplePoint {
                keyframe,
                shown_at: keyframe,
            },
            _ => SamplePoint {
                keyframe: next
                    .checked_sub(1)
                    .and_then(|before| keyframes.get(before))
                    .copied()
                    .unwrap_or(0),
                shown_at: window.start,
            },
        };
        points.push(point);
    }
    points
}

/// The thumbnail size for a picture `display_width` by `display_height`
/// (after its sample aspect ratio) at `width`: Jellyfin's even width, not
/// wider than the picture, and the height that keeps the aspect, even
/// (`scale=trunc(min(max(iw,ih*a),W)/2)*2:trunc(ow/a/2)*2`), at least
/// two pixels each way.
#[must_use]
pub fn thumbnail_size(width: u32, display_width: u32, display_height: u32) -> ThumbnailSize {
    let width = (width.min(display_width) / 2 * 2).max(2);
    let height = if display_width == 0 {
        0
    } else {
        let exact = u64::from(width) * u64::from(display_height) / u64::from(display_width);
        u32::try_from(exact / 2 * 2).unwrap_or(u32::MAX)
    };
    ThumbnailSize {
        width,
        height: height.max(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = TICKS_PER_SECOND;

    #[test]
    fn windows_round_like_ffmpegs_fps_filter() {
        assert_eq!(windows(180 * SECOND, 10_000).len(), 18);
        // jellyfin-ffmpeg's `fps=0.1` kept 18 pictures of 180.013 s.
        assert_eq!(windows(180 * SECOND + 130_000, 10_000).len(), 18);
        assert_eq!(windows(184 * SECOND, 10_000).len(), 18);
        assert_eq!(windows(185 * SECOND, 10_000).len(), 19);
        assert_eq!(windows(SECOND, 10_000).len(), 1);
        assert_eq!(windows(0, 10_000).len(), 0);
        assert_eq!(
            windows(25 * SECOND, 10_000)[2],
            SampleWindow {
                start: 20 * SECOND,
                end: 30 * SECOND
            }
        );
    }

    #[test]
    fn keyframes_inside_windows_are_used_alone() {
        let keyframes = [0, 5 * SECOND, 12 * SECOND, 31 * SECOND];
        let points = sample_points(&windows(40 * SECOND, 10_000), &keyframes);
        assert_eq!(
            points,
            [
                SamplePoint {
                    keyframe: 0,
                    shown_at: 0
                },
                SamplePoint {
                    keyframe: 12 * SECOND,
                    shown_at: 12 * SECOND
                },
                // No keyframe in 20-30 s: decode from 12 s to 20 s.
                SamplePoint {
                    keyframe: 12 * SECOND,
                    shown_at: 20 * SECOND
                },
                SamplePoint {
                    keyframe: 31 * SECOND,
                    shown_at: 31 * SECOND
                },
            ]
        );
        assert!(points[0].keyframe_only());
        assert!(!points[2].keyframe_only());
        assert_eq!(sample_points(&windows(SECOND, 10_000), &[])[0].keyframe, 0);
    }

    #[test]
    fn sizes_follow_jellyfins_scale() {
        assert_eq!(
            thumbnail_size(320, 1920, 1080),
            ThumbnailSize {
                width: 320,
                height: 180
            }
        );
        assert_eq!(
            thumbnail_size(320, 1920, 800),
            ThumbnailSize {
                width: 320,
                height: 132
            }
        );
        assert_eq!(
            thumbnail_size(321, 300, 200),
            ThumbnailSize {
                width: 300,
                height: 200
            }
        );
        assert_eq!(
            thumbnail_size(1, 1, 1),
            ThumbnailSize {
                width: 2,
                height: 2
            }
        );
    }
}
