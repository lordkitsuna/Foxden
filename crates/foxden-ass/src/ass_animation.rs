//! Time in ASS events: where a moving event is, how faded it is, and
//! the styles its `\t` transforms and karaoke give its runs at a moment,
//! as libass computes them (ADR 0036). Transforms interpolate the
//! animatable values (sizes, scales, spacing, outlines, shadows, blur,
//! colours and alpha, rotation and shear; others are left alone) by the
//! transform's progress raised to its acceleration.

use crate::ass_color::AssColor;
use crate::ass_tags::AssTag;
use crate::ass_tags::ClipRect;
use crate::ass_tags::KaraokeKind;
use crate::ass_tags::Point;
use crate::ass_tags::TimeSpan;
use crate::ass_text::Fade;
use crate::ass_text::Placement;
use crate::ass_text::RunStyle;
use crate::ass_text::StyledEvent;
use crate::ass_text::TextItem;
use crate::ass_text::Transform;
use crate::ass_transform::Rotation;

impl StyledEvent {
    /// Where the alignment's anchor is at `time` (seconds), when the
    /// event is positioned.
    pub fn anchor_at(&self, time: f64) -> Option<Point> {
        match self.placement {
            Placement::Margins => None,
            Placement::At { x, y } => Some(Point { x, y }),
            Placement::Moving { from, to, times } => {
                let elapsed = (time - self.start) * 1000.0;
                // libass: the times in either order; none, or both at or
                // before the start, are the whole event.
                let (mut start, mut end) = times.map_or((0.0, 0.0), |span| {
                    (span.start.min(span.end), span.start.max(span.end))
                });
                if start <= 0.0 && end <= 0.0 {
                    (start, end) = (0.0, (self.end - self.start) * 1000.0);
                }
                let progress = if elapsed <= start {
                    0.0
                } else if elapsed >= end {
                    1.0
                } else {
                    (elapsed - start) / (end - start)
                };
                Some(Point {
                    x: from.x + (to.x - from.x) * progress,
                    y: from.y + (to.y - from.y) * progress,
                })
            }
        }
    }

    /// The fade's transparency at `time` (0 none, 255 invisible).
    pub fn fade_at(&self, time: f64) -> f64 {
        let elapsed = (time - self.start) * 1000.0;
        let duration = (self.end - self.start) * 1000.0;
        match self.fade {
            None => 0.0,
            Some(Fade::Simple { fade_in, fade_out }) => {
                let times = [0.0, fade_in, duration - fade_out, duration];
                complex_fade([255.0, 0.0, 255.0], times, elapsed)
            }
            Some(Fade::Complex { alphas, times }) => complex_fade(alphas, times, elapsed),
        }
    }

    /// Whether the event changes while it shows (it must be redrawn).
    pub fn is_animated(&self) -> bool {
        let runs_change = self.items.iter().any(|item| match item {
            TextItem::Run(run) => run.style.karaoke.is_some() || !run.style.transforms.is_empty(),
            TextItem::Break => false,
        });
        self.fade.is_some()
            || matches!(self.placement, Placement::Moving { .. })
            || !self.clip_transforms.is_empty()
            || runs_change
    }

    /// The event as it shows at `time` (seconds): each run's transforms
    /// and karaoke, and the clip's transforms, applied.
    #[must_use]
    pub fn at(&self, time: f64) -> Self {
        let elapsed = (time - self.start) * 1000.0;
        let duration = (self.end - self.start) * 1000.0;
        let mut resolved = self.clone();
        for item in &mut resolved.items {
            if let TextItem::Run(run) = item {
                run.style = style_at(&run.style, elapsed, duration);
            }
        }
        if let Some(clip) = resolved.clip.as_mut() {
            for transform in &self.clip_transforms {
                let progress = progress(transform, elapsed, duration);
                for tag in &transform.tags {
                    if let AssTag::Clip {
                        rect: Some(target), ..
                    } = tag
                    {
                        clip.rect = ClipRect {
                            left: lerp(clip.rect.left, target.left, progress),
                            top: lerp(clip.rect.top, target.top, progress),
                            right: lerp(clip.rect.right, target.right, progress),
                            bottom: lerp(clip.rect.bottom, target.bottom, progress),
                        };
                    }
                }
            }
        }
        resolved.clip_transforms.clear();
        resolved
    }
}

/// libass's `\fade`: a1 before t1, a1 to a2 from t1 to t2, a2 until t3,
/// a2 to a3 until t4, then a3.
fn complex_fade(alphas: [f64; 3], times: [f64; 4], elapsed: f64) -> f64 {
    let [a1, a2, a3] = alphas;
    let [t1, t2, t3, t4] = times;
    let ramp = |from: f64, to: f64, start: f64, end: f64| {
        if end > start {
            from + (to - from) * (elapsed - start) / (end - start)
        } else {
            to
        }
    };
    let alpha = if elapsed < t1 {
        a1
    } else if elapsed < t2 {
        ramp(a1, a2, t1, t2)
    } else if elapsed < t3 {
        a2
    } else if elapsed < t4 {
        ramp(a2, a3, t3, t4)
    } else {
        a3
    };
    alpha.clamp(0.0, 255.0)
}

/// How far `transform` has gone at `elapsed` ms (0 to 1, accelerated).
pub fn progress(transform: &Transform, elapsed: f64, duration: f64) -> f64 {
    // libass: an end of 0 (or none) is the event's end.
    let span = match transform.span {
        Some(span) if span.end != 0.0 => span,
        span => TimeSpan {
            start: span.map_or(0.0, |span| span.start),
            end: duration,
        },
    };
    if elapsed < span.start {
        // Not started: nothing, whatever the acceleration.
        return 0.0;
    }
    if elapsed >= span.end || span.end <= span.start {
        return 1.0;
    }
    ((elapsed - span.start) / (span.end - span.start)).powf(transform.acceleration.max(0.0))
}

/// `style` at `elapsed` ms of an event lasting `duration` ms.
fn style_at(style: &RunStyle, elapsed: f64, duration: f64) -> RunStyle {
    let mut current = style.clone();
    current.transforms.clear();
    for transform in &style.transforms {
        let progress = progress(transform, elapsed, duration);
        if progress <= 0.0 {
            continue;
        }
        let mut target = current.clone();
        for tag in &transform.tags {
            target.apply(tag, style);
        }
        current = interpolate(&current, &target, progress);
    }
    if let Some(karaoke) = style.karaoke {
        apply_karaoke(
            &mut current,
            karaoke.kind,
            karaoke_progress(karaoke.start, karaoke.duration, elapsed),
        );
    }
    current
}

/// How much of a karaoke syllable starting at `start` ms and lasting
/// `duration` ms is sung at `elapsed` ms (0 to 1).
pub fn karaoke_progress(start: f64, duration: f64, elapsed: f64) -> f64 {
    if elapsed < start {
        0.0
    } else if duration <= 0.0 || elapsed >= start + duration {
        1.0
    } else {
        (elapsed - start) / duration
    }
}

/// Karaoke colours: before its time a syllable is in the secondary colour
/// (`\ko` without its outline); `\kf` fills from the left while sung.
fn apply_karaoke(style: &mut RunStyle, kind: KaraokeKind, progress: f64) {
    match kind {
        KaraokeKind::Sweep if progress > 0.0 && progress < 1.0 => style.sweep = Some(progress),
        _ if progress > 0.0 => {}
        KaraokeKind::Outline => {
            style.colors[0] = style.colors[1];
            style.colors[2] = style.colors[2].with_alpha(255);
        }
        KaraokeKind::Instant | KaraokeKind::Sweep => style.colors[0] = style.colors[1],
    }
}

/// The animatable values of `from` moved `progress` of the way to `to`.
fn interpolate(from: &RunStyle, to: &RunStyle, progress: f64) -> RunStyle {
    let mut style = from.clone();
    let value = |from: f64, to: f64| lerp(from, to, progress);
    style.font_size = value(from.font_size, to.font_size);
    style.border_x = value(from.border_x, to.border_x);
    style.border_y = value(from.border_y, to.border_y);
    style.shadow_x = value(from.shadow_x, to.shadow_x);
    style.shadow_y = value(from.shadow_y, to.shadow_y);
    style.blur = value(from.blur, to.blur);
    style.edge_blur = value(from.edge_blur, to.edge_blur);
    style.scale_x = value(from.scale_x, to.scale_x);
    style.scale_y = value(from.scale_y, to.scale_y);
    style.spacing = value(from.spacing, to.spacing);
    style.rotation = Rotation {
        x: value(from.rotation.x, to.rotation.x),
        y: value(from.rotation.y, to.rotation.y),
        z: value(from.rotation.z, to.rotation.z),
        shear_x: value(from.rotation.shear_x, to.rotation.shear_x),
        shear_y: value(from.rotation.shear_y, to.rotation.shear_y),
    };
    for (index, color) in style.colors.iter_mut().enumerate() {
        *color = mix(from.colors[index], to.colors[index], progress);
    }
    style
}

fn mix(from: AssColor, to: AssColor, progress: f64) -> AssColor {
    let channel = |from: u8, to: u8| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "between two channel values"
        )]
        let mixed = lerp(f64::from(from), f64::from(to), progress).round() as u8;
        mixed
    };
    AssColor {
        red: channel(from.red, to.red),
        green: channel(from.green, to.green),
        blue: channel(from.blue, to.blue),
        alpha: channel(from.alpha, to.alpha),
    }
}

fn lerp(from: f64, to: f64, progress: f64) -> f64 {
    from + (to - from) * progress
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ass_script::AssScript;

    fn styled(start: &str, text: &str) -> StyledEvent {
        let script = AssScript::parse(&format!(
            "[Script Info]\nPlayResX: 1280\nPlayResY: 720\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, Angle\nStyle: Default,Sans,40,&H00FFFFFF,&H000000FF,&H00000000,5\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,{start},0:00:10.00,Default,{text}\n"
        ));
        StyledEvent::new(&script.events[0], &script)
    }

    fn first_style(event: &StyledEvent) -> &RunStyle {
        event
            .items
            .iter()
            .find_map(|item| match item {
                TextItem::Run(run) => Some(&run.style),
                TextItem::Break => None,
            })
            .expect("a run")
    }

    #[test]
    fn moves_interpolate() {
        let event = styled("0:00:00.00", r"{\move(0,100,100,0,1000,3000)}x");
        let at = |x, y| Some(Point { x, y });
        assert_eq!(event.anchor_at(0.5), at(0.0, 100.0), "before t1");
        assert_eq!(event.anchor_at(2.0), at(50.0, 50.0));
        assert_eq!(event.anchor_at(9.0), at(100.0, 0.0), "after t2");
        let whole = styled("0:00:00.00", r"{\move(0,0,100,0)}x");
        assert_eq!(whole.anchor_at(5.0), at(50.0, 0.0), "over the event");
        assert!(whole.is_animated());
        let reversed = styled("0:00:00.00", r"{\move(0,0,100,0,3000,1000)}x");
        assert_eq!(reversed.anchor_at(2.0), at(50.0, 0.0), "times swapped");
        let jump = styled("0:00:00.00", r"{\move(0,0,100,0,500,500)}x");
        assert_eq!(jump.anchor_at(0.4), at(0.0, 0.0));
        assert_eq!(jump.anchor_at(0.6), at(100.0, 0.0), "a jump at 500 ms");
    }

    #[test]
    fn fades() {
        let event = styled("0:00:00.00", r"{\fad(1000,2000)}x");
        assert_eq!(event.fade_at(0.0), 255.0);
        assert_eq!(event.fade_at(0.5), 127.5);
        assert_eq!(event.fade_at(5.0), 0.0);
        assert_eq!(event.fade_at(9.0), 127.5);
        assert_eq!(event.fade_at(10.0), 255.0);
        let complex = styled("0:00:00.00", r"{\fade(255,0,128,0,1000,4000,6000)}x");
        assert_eq!(complex.fade_at(0.5), 127.5);
        assert_eq!(complex.fade_at(2.0), 0.0);
        assert_eq!(complex.fade_at(5.0), 64.0);
        assert_eq!(complex.fade_at(8.0), 128.0);
    }

    #[test]
    fn transforms_interpolate_with_acceleration() {
        let event = styled("0:00:00.00", r"{\t(1000,3000,2,\fs80\frz95\c&H0000FF&)}x");
        assert!(event.is_animated());
        let before = event.at(0.5);
        assert_eq!(first_style(&before).font_size, 40.0);
        assert_eq!(first_style(&before).rotation.z, 5.0, "the style's angle");
        let half = event.at(2.0);
        let style = first_style(&half);
        assert_eq!(style.font_size, 50.0, "(1/2)^2 of the way");
        assert_eq!(style.rotation.z, 27.5);
        assert_eq!(style.colors[0].green, 191, "colours mix too");
        assert!(style.transforms.is_empty(), "resolved");
        let after = event.at(5.0);
        assert_eq!(first_style(&after).font_size, 80.0);
        assert_eq!(first_style(&after).colors[0], AssColor::parse("&H000000FF"));
        let whole = styled("0:00:00.00", r"{\t(\fscx200)}x");
        assert_eq!(first_style(&whole.at(5.0)).scale_x, 150.0, "over the event");
        let to_the_end = styled("0:00:00.00", r"{\t(5000,0,\fscx200)}x");
        assert_eq!(
            first_style(&to_the_end.at(7.5)).scale_x,
            150.0,
            "an end of 0 is the event's end"
        );
    }

    #[test]
    fn karaoke_colours() {
        let event = styled("0:00:00.00", r"{\k100}one{\kf200}two{\ko50}three");
        let styles: Vec<RunStyle> = event
            .at(1.5)
            .items
            .into_iter()
            .filter_map(|item| match item {
                TextItem::Run(run) => Some(run.style),
                TextItem::Break => None,
            })
            .collect();
        assert_eq!(styles[0].colors[0], AssColor::parse("&H00FFFFFF"), "sung");
        assert_eq!(styles[1].sweep, Some(0.25), "a quarter swept");
        assert_eq!(
            styles[2].colors[0],
            AssColor::parse("&H000000FF"),
            "still to come"
        );
        assert_eq!(styles[2].colors[2].alpha, 255, "\\ko hides the outline");
        assert_eq!(karaoke_progress(1000.0, 0.0, 1000.0), 1.0);
        assert_eq!(karaoke_progress(1000.0, 500.0, 900.0), 0.0);
    }

    #[test]
    fn clips_move_with_transforms() {
        let event = styled(
            "0:00:00.00",
            r"{\clip(0,0,100,100)\t(0,1000,\clip(100,100,300,300))}x",
        );
        let clip = event.at(0.5).clip.expect("a clip");
        assert_eq!(
            clip.rect,
            ClipRect {
                left: 50.0,
                top: 50.0,
                right: 200.0,
                bottom: 200.0
            }
        );
        assert!(!clip.inverse);
    }
}
