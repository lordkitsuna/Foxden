//! `SubtitleScaling`: how Jellyfin fits a picture subtitle's canvas to
//! the output (`GetGraphicalSubPreProcessFilters`), as ffmpeg filters
//! and as rectangles the GPU stage draws bitmaps in (ADR 0057).

use foxden_core::MediaStream;

use crate::encoding_job::EncodingJob;
use crate::subtitles::subtitle_picture::SubtitleBitmap;

/// The canvas scaled to `width` x `height`: stretched when its shape is
/// the output's (within 0.01), otherwise scaled to the height, centred
/// and padded or cropped to the width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleScaling {
    pub width: u32,
    pub height: u32,
    pub stretched: bool,
}

/// Where a bitmap is drawn on the output, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl SubtitleScaling {
    /// The scaling from the video's size, the subtitle's, and the
    /// requested size and ceilings; `None` when the output size is
    /// unknown (Jellyfin then draws no subtitle).
    #[must_use]
    pub fn new(
        video: (Option<i32>, Option<i32>),
        subtitle: (Option<i32>, Option<i32>),
        requested: (Option<i32>, Option<i32>),
        ceilings: (Option<i32>, Option<i32>),
    ) -> Option<Self> {
        let (width, height) = fixed_output_size(video, requested, ceilings)?;
        let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
        if width == 0 || height == 0 {
            return None;
        }
        let mut stretched = false;
        if let (Some(sub_width), Some(sub_height)) = subtitle
            && sub_width > 0
            && sub_height > 0
        {
            let video_ratio = f64::from(width) / f64::from(height);
            let subtitle_ratio = f64::from(sub_width) / f64::from(sub_height);
            stretched = (video_ratio - subtitle_ratio).abs() < 0.01;
        }
        Some(Self {
            width,
            height,
            stretched,
        })
    }

    /// The scaling for `job` burning `subtitle` into `video` (its size
    /// turned by a quarter rotation).
    #[must_use]
    pub fn for_job(job: &EncodingJob, video: &MediaStream, subtitle: &MediaStream) -> Option<Self> {
        let request = &job.request;
        let swap = video
            .video
            .rotation
            .is_some_and(|rotation| rotation.abs() == 90);
        let size = if swap {
            (video.video.height, video.video.width)
        } else {
            (video.video.width, video.video.height)
        };
        Self::new(
            size,
            (subtitle.video.width, subtitle.video.height),
            (request.width, request.height),
            (request.max_width, request.max_height),
        )
    }

    /// The ffmpeg filters, from the subtitle's input to the overlay.
    #[must_use]
    pub fn filters(&self) -> String {
        let Self { width, height, .. } = *self;
        if self.stretched {
            return format!("scale,scale={width}:{height}:fast_bilinear");
        }
        format!(
            "scale,scale=-1:{height}:fast_bilinear,crop,pad=max({width}\\,iw):max({height}\\,ih):(ow-iw)/2:(oh-ih)/2:black@0,crop={width}:{height}"
        )
    }

    /// Where `bitmap`, on a canvas of `canvas_width` x `canvas_height`
    /// (ffmpeg's `sub2video` canvas), lands on the output; `None` when it
    /// does not fit the canvas, which `sub2video` skips. The canvas goes
    /// through the filters as yuva420p (the overlay's input format), so
    /// `pad` and `crop` offsets are even.
    #[must_use]
    pub fn place(
        &self,
        canvas_width: u32,
        canvas_height: u32,
        bitmap: &SubtitleBitmap,
    ) -> Option<OverlayRect> {
        let fits = |start: u32, length: u32, side: u32| {
            start.checked_add(length).is_some_and(|end| end <= side)
        };
        if canvas_width == 0
            || canvas_height == 0
            || !fits(bitmap.x, bitmap.width, canvas_width)
            || !fits(bitmap.y, bitmap.height, canvas_height)
        {
            return None;
        }
        let (scaled_width, left) = if self.stretched {
            (i64::from(self.width), 0)
        } else {
            self.scaled_width_and_left(canvas_width, canvas_height)
        };
        let across = to_float(scaled_width) / f64::from(canvas_width);
        let down = f64::from(self.height) / f64::from(canvas_height);
        Some(OverlayRect {
            left: narrow(to_float(left) + f64::from(bitmap.x) * across),
            top: narrow(f64::from(bitmap.y) * down),
            width: narrow(f64::from(bitmap.width) * across),
            height: narrow(f64::from(bitmap.height) * down),
        })
    }

    /// `scale=-1:H` (`av_rescale`), then `pad` centring a narrower
    /// canvas (truncated, made even) or `crop` centring a wider one
    /// (`lrint`, made even, after `pad` made its width even).
    fn scaled_width_and_left(&self, canvas_width: u32, canvas_height: u32) -> (i64, i64) {
        let width = i64::from(self.width);
        let scaled = foxden_probe::rescale(
            i64::from(self.height),
            i64::from(canvas_width),
            i64::from(canvas_height),
        );
        if scaled <= width {
            (scaled, ((width - scaled) / 2) & !1)
        } else {
            let padded = scaled & !1;
            let crop = to_float(padded - width) / 2.0;
            #[expect(clippy::cast_possible_truncation, reason = "a picture width")]
            let crop = crop.round_ties_even() as i64;
            (scaled, -(crop & !1))
        }
    }
}

fn to_float(value: i64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "picture sizes")]
    let value = value as f64;
    value
}

fn narrow(value: f64) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "picture coordinates")]
    let value = value as f32;
    value
}

/// `GetFixedOutputSize`: the requested size, else the video's, held
/// within the ceilings (and 4096) and made even.
fn fixed_output_size(
    video: (Option<i32>, Option<i32>),
    requested: (Option<i32>, Option<i32>),
    ceilings: (Option<i32>, Option<i32>),
) -> Option<(i32, i32)> {
    let input_width = video.0.or(requested.0)?;
    let input_height = video.1.or(requested.1)?;
    let mut width = requested.0.unwrap_or(input_width);
    let mut height = requested.1.unwrap_or(input_height);
    let max_width = ceilings.0.unwrap_or(width).min(4096);
    let max_height = ceilings.1.unwrap_or(height).min(4096);
    if width > max_width || height > max_height {
        let scale = (f64::from(max_width) / f64::from(width))
            .min(f64::from(max_height) / f64::from(height));
        // `Convert.ToInt32` rounds half to even.
        #[expect(clippy::cast_possible_truncation, reason = "sizes within 4096")]
        let scaled = |value: i32| (f64::from(value) * scale).round_ties_even() as i32;
        width = max_width.min(scaled(width));
        height = max_height.min(scaled(height));
    }
    Some((2 * (width / 2), 2 * (height / 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_subtitle_scaling() {
        assert_eq!(
            SubtitleScaling::new(
                (Some(3840), Some(2160)),
                (Some(1920), Some(1080)),
                (None, None),
                (Some(1920), None)
            )
            .map(|scaling| scaling.filters())
            .as_deref(),
            Some("scale,scale=1920:1080:fast_bilinear"),
            "a 1080p PGS on 2160p video scaled to the 1080p output"
        );
        assert_eq!(
            SubtitleScaling::new(
                (Some(1440), Some(1080)),
                (Some(1920), Some(1080)),
                (None, None),
                (None, None)
            )
            .map(|scaling| scaling.filters())
            .as_deref(),
            Some(
                "scale,scale=-1:1080:fast_bilinear,crop,pad=max(1440\\,iw):max(1080\\,ih):(ow-iw)/2:(oh-ih)/2:black@0,crop=1440:1080"
            ),
            "another shape is padded and cropped"
        );
        assert_eq!(
            SubtitleScaling::new((None, None), (None, None), (None, None), (None, None)),
            None,
            "no size, no overlay (Jellyfin then draws nothing)"
        );
    }

    #[test]
    fn output_sizes() {
        assert_eq!(
            super::fixed_output_size((Some(1921), Some(1081)), (None, None), (None, None)),
            Some((1920, 1080))
        );
        assert_eq!(
            super::fixed_output_size((Some(7680), Some(4320)), (None, None), (None, None)),
            Some((4096, 2304)),
            "never past 4096"
        );
        assert_eq!(
            super::fixed_output_size((Some(1920), Some(1080)), (Some(1280), None), (None, None)),
            Some((1280, 1080)),
            "a requested width alone keeps the height, as in Jellyfin"
        );
    }

    fn bitmap(x: u32, y: u32, width: u32, height: u32) -> SubtitleBitmap {
        SubtitleBitmap {
            x,
            y,
            width,
            height,
            rgba: Vec::new(),
            forced: false,
        }
    }

    #[test]
    fn bitmaps_land_where_the_filters_put_them() {
        let rect = |left, top, width, height| OverlayRect {
            left,
            top,
            width,
            height,
        };
        // 1080p PGS on 720p: stretched.
        let stretched = SubtitleScaling::new(
            (Some(1920), Some(1080)),
            (Some(1920), Some(1080)),
            (None, None),
            (Some(1280), Some(720)),
        )
        .expect("scaling");
        assert!(stretched.stretched);
        assert_eq!(
            stretched.place(1920, 1080, &bitmap(300, 900, 600, 90)),
            Some(rect(200.0, 600.0, 400.0, 60.0))
        );
        // A 720x480 DVD canvas on 1280x720: 1080 wide, padded by 100.
        let padded = SubtitleScaling::new(
            (Some(1280), Some(720)),
            (Some(720), Some(480)),
            (None, None),
            (None, None),
        )
        .expect("scaling");
        assert!(!padded.stretched);
        assert_eq!(
            padded.place(720, 480, &bitmap(0, 400, 720, 80)),
            Some(rect(100.0, 600.0, 1080.0, 120.0))
        );
        // 1080p PGS on 1440x1080: 1920 wide, cropped by 240.
        let cropped = SubtitleScaling::new(
            (Some(1440), Some(1080)),
            (Some(1920), Some(1080)),
            (None, None),
            (None, None),
        )
        .expect("scaling");
        assert_eq!(
            cropped.place(1920, 1080, &bitmap(240, 0, 10, 10)),
            Some(rect(0.0, 0.0, 10.0, 10.0))
        );
        // Odd offsets are made even: 100x100 on 1002x100 pads by 450.
        let odd = SubtitleScaling::new(
            (Some(1002), Some(100)),
            (Some(100), Some(100)),
            (None, None),
            (None, None),
        )
        .expect("scaling");
        assert_eq!(
            odd.place(100, 100, &bitmap(0, 0, 1, 1)),
            Some(rect(450.0, 0.0, 1.0, 1.0))
        );
        assert_eq!(
            stretched.place(1920, 1080, &bitmap(1900, 0, 21, 10)),
            None,
            "past the canvas: skipped"
        );
    }
}
