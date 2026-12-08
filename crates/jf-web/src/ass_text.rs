//! `StyledEvent`: a dialogue event with its override tags applied: runs
//! of text, each with the style it is drawn in, line breaks, and the
//! event-wide settings (alignment, position, movement, fade) the first
//! tag of each kind fixes, as libass applies them (ADR 0036).

use crate::ass_color::AssColor;
use crate::ass_script::AssEvent;
use crate::ass_script::AssScript;
use crate::ass_script::AssStyle;
use crate::ass_tags;
use crate::ass_tags::AssPiece;
use crate::ass_tags::AssTag;
use crate::ass_tags::BreakKind;
use crate::ass_tags::ColorSlot;
use crate::ass_tags::Point;
use crate::ass_tags::TimeSpan;

/// How a run of text is drawn (script pixels, before scaling).
#[derive(Debug, Clone, PartialEq)]
pub struct RunStyle {
    pub font_name: String,
    pub font_size: f64,
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strike_out: bool,
    /// Primary, secondary, outline, back.
    pub colors: [AssColor; 4],
    pub border_x: f64,
    pub border_y: f64,
    pub shadow_x: f64,
    pub shadow_y: f64,
    pub blur: f64,
    pub edge_blur: f64,
    /// Percent.
    pub scale_x: f64,
    pub scale_y: f64,
    pub spacing: f64,
}

impl RunStyle {
    /// A style's values.
    pub fn of(style: &AssStyle) -> Self {
        Self {
            font_name: style.font_name.clone(),
            font_size: style.font_size,
            weight: style.weight,
            italic: style.italic,
            underline: style.underline,
            strike_out: style.strike_out,
            colors: [style.primary, style.secondary, style.outline, style.back],
            border_x: style.outline_width,
            border_y: style.outline_width,
            shadow_x: style.shadow,
            shadow_y: style.shadow,
            blur: 0.0,
            edge_blur: 0.0,
            scale_x: style.scale_x,
            scale_y: style.scale_y,
            spacing: style.spacing,
        }
    }

    pub fn color(&self, slot: ColorSlot) -> AssColor {
        self.colors[slot_index(slot)]
    }

    /// Applies one style tag (`base` is what resets go back to); tags
    /// that are not about a run's style are ignored.
    fn apply(&mut self, tag: &AssTag, base: &Self) {
        match tag {
            AssTag::Bold(weight) => self.weight = weight.unwrap_or(base.weight),
            AssTag::Italic(on) => self.italic = on.unwrap_or(base.italic),
            AssTag::Underline(on) => self.underline = on.unwrap_or(base.underline),
            AssTag::StrikeOut(on) => self.strike_out = on.unwrap_or(base.strike_out),
            AssTag::Border(width) => {
                self.border_x = width.unwrap_or(base.border_x);
                self.border_y = width.unwrap_or(base.border_y);
            }
            AssTag::BorderX(width) => self.border_x = width.unwrap_or(base.border_x),
            AssTag::BorderY(width) => self.border_y = width.unwrap_or(base.border_y),
            AssTag::Shadow(depth) => {
                self.shadow_x = depth.unwrap_or(base.shadow_x);
                self.shadow_y = depth.unwrap_or(base.shadow_y);
            }
            AssTag::ShadowX(depth) => self.shadow_x = depth.unwrap_or(base.shadow_x),
            AssTag::ShadowY(depth) => self.shadow_y = depth.unwrap_or(base.shadow_y),
            AssTag::Blur(radius) => self.blur = radius.unwrap_or(0.0),
            AssTag::EdgeBlur(strength) => self.edge_blur = strength.unwrap_or(0.0),
            AssTag::FontName(name) => {
                self.font_name = name.clone().unwrap_or_else(|| base.font_name.clone());
            }
            AssTag::FontSize(size) => self.font_size = size.unwrap_or(base.font_size),
            AssTag::ScaleX(scale) => self.scale_x = scale.unwrap_or(base.scale_x),
            AssTag::ScaleY(scale) => self.scale_y = scale.unwrap_or(base.scale_y),
            AssTag::ScaleReset => {
                self.scale_x = base.scale_x;
                self.scale_y = base.scale_y;
            }
            AssTag::Spacing(spacing) => self.spacing = spacing.unwrap_or(base.spacing),
            AssTag::Color(slot, color) => {
                let index = slot_index(*slot);
                let rgb = color.unwrap_or(base.colors[index]);
                self.colors[index] = self.colors[index].with_rgb_of(rgb);
            }
            AssTag::Alpha(slot, alpha) => {
                let indexes = match slot {
                    Some(slot) => vec![slot_index(*slot)],
                    None => vec![0, 1, 2, 3],
                };
                for index in indexes {
                    let alpha = alpha.unwrap_or(base.colors[index].alpha);
                    self.colors[index] = self.colors[index].with_alpha(alpha);
                }
            }
            _ => {}
        }
    }
}

fn slot_index(slot: ColorSlot) -> usize {
    match slot {
        ColorSlot::Primary => 0,
        ColorSlot::Secondary => 1,
        ColorSlot::Outline => 2,
        ColorSlot::Back => 3,
    }
}

/// A run of text in one style.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: RunStyle,
}

/// What an event's text is made of, soft breaks resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum TextItem {
    Run(Run),
    Break,
}

/// Where an event is placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Placement {
    /// By alignment and margins.
    Margins,
    /// `\pos`: the alignment's anchor at this point.
    At { x: f64, y: f64 },
    /// `\move`: from one point to another, between two times (ms from
    /// the event's start; the whole event when absent).
    Moving {
        from: Point,
        to: Point,
        times: Option<TimeSpan>,
    },
}

/// An event's fade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fade {
    /// `\fad(in,out)`, ms.
    Simple { fade_in: f64, fade_out: f64 },
    /// `\fade(a1,a2,a3,t1,t2,t3,t4)`.
    Complex { alphas: [f64; 3], times: [f64; 4] },
}

/// The script's margins for an event, in script pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Margins {
    pub left: f64,
    pub right: f64,
    pub vertical: f64,
}

/// A dialogue event ready for layout.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledEvent {
    pub layer: i32,
    pub start: f64,
    pub end: f64,
    pub items: Vec<TextItem>,
    pub alignment: u8,
    pub wrap_style: u8,
    pub margins: Margins,
    pub placement: Placement,
    pub fade: Option<Fade>,
    /// 1 outline and shadow, 3 opaque boxes.
    pub border_style: u8,
}

impl StyledEvent {
    /// Applies `event`'s tags over its style in `script`.
    pub fn new(event: &AssEvent, script: &AssScript) -> Self {
        let style = script.style(&event.style);
        let margin = |own: f64, style: f64| if own > 0.0 { own } else { style };
        let mut styled = Self {
            layer: event.layer,
            start: event.start,
            end: event.end,
            items: Vec::new(),
            alignment: style.alignment,
            wrap_style: script.wrap_style,
            margins: Margins {
                left: margin(event.margin_left, style.margin_left),
                right: margin(event.margin_right, style.margin_right),
                vertical: margin(event.margin_vertical, style.margin_vertical),
            },
            placement: Placement::Margins,
            fade: None,
            border_style: style.border_style,
        };
        let base = RunStyle::of(&style);
        let mut current = base.clone();
        let mut fixed = Fixed::default();
        let mut drawing = false;
        let mut soft_breaks = Vec::new();
        for piece in ass_tags::parse(&event.text) {
            match piece {
                AssPiece::Text(text) if !drawing => styled.push_text(text, &current),
                AssPiece::Text(_) => {}
                AssPiece::Break(kind) => {
                    if kind == BreakKind::Soft {
                        soft_breaks.push(styled.items.len());
                    }
                    styled.items.push(TextItem::Break);
                }
                AssPiece::Tag(AssTag::Reset(name)) => {
                    current = match name {
                        Some(name) => RunStyle::of(&script.style(&name)),
                        None => base.clone(),
                    };
                }
                AssPiece::Tag(AssTag::Drawing(scale)) => drawing = scale > 0,
                AssPiece::Tag(tag) => {
                    styled.apply_event_tag(&tag, &mut fixed);
                    current.apply(&tag, &base);
                }
            }
        }
        // `\n` breaks only with wrap style 2; elsewhere it is a space.
        if styled.wrap_style != 2 {
            for index in soft_breaks.into_iter().rev() {
                styled.items[index] = TextItem::Run(Run {
                    text: " ".to_owned(),
                    style: styled.style_near(index).unwrap_or_else(|| base.clone()),
                });
            }
        }
        styled
    }

    fn push_text(&mut self, text: String, style: &RunStyle) {
        if let Some(TextItem::Run(last)) = self.items.last_mut()
            && last.style == *style
        {
            last.text.push_str(&text);
            return;
        }
        self.items.push(TextItem::Run(Run {
            text,
            style: style.clone(),
        }));
    }

    /// The style of the run before (or else after) `index`.
    fn style_near(&self, index: usize) -> Option<RunStyle> {
        let before = self.items[..index].iter().rev();
        let after = self.items[index..].iter();
        before.chain(after).find_map(|item| match item {
            TextItem::Run(run) => Some(run.style.clone()),
            TextItem::Break => None,
        })
    }

    /// Event-wide tags: the first of each kind counts.
    fn apply_event_tag(&mut self, tag: &AssTag, fixed: &mut Fixed) {
        match tag {
            AssTag::Alignment(alignment) if !fixed.alignment => {
                self.alignment = *alignment;
                fixed.alignment = true;
            }
            AssTag::Position { x, y } if !fixed.placement => {
                self.placement = Placement::At { x: *x, y: *y };
                fixed.placement = true;
            }
            AssTag::Move { from, to, times } if !fixed.placement => {
                self.placement = Placement::Moving {
                    from: *from,
                    to: *to,
                    times: *times,
                };
                fixed.placement = true;
            }
            AssTag::Fade { fade_in, fade_out } if self.fade.is_none() => {
                self.fade = Some(Fade::Simple {
                    fade_in: *fade_in,
                    fade_out: *fade_out,
                });
            }
            AssTag::FadeComplex { alphas, times } if self.fade.is_none() => {
                self.fade = Some(Fade::Complex {
                    alphas: *alphas,
                    times: *times,
                });
            }
            AssTag::WrapStyle(style) => self.wrap_style = *style,
            _ => {}
        }
    }

    /// Where the alignment's anchor is at `time` (seconds), when the
    /// event is positioned.
    pub fn anchor_at(&self, time: f64) -> Option<Point> {
        match self.placement {
            Placement::Margins => None,
            Placement::At { x, y } => Some(Point { x, y }),
            Placement::Moving { from, to, times } => {
                let elapsed = (time - self.start) * 1000.0;
                let span = times
                    .filter(|span| span.end > span.start)
                    .unwrap_or(TimeSpan {
                        start: 0.0,
                        end: (self.end - self.start) * 1000.0,
                    });
                let progress = if span.end > span.start {
                    ((elapsed - span.start) / (span.end - span.start)).clamp(0.0, 1.0)
                } else {
                    1.0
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
        self.fade.is_some() || matches!(self.placement, Placement::Moving { .. })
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

/// Which event-wide tags have been seen.
#[derive(Debug, Default)]
struct Fixed {
    alignment: bool,
    placement: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "[Script Info]
PlayResX: 1280
PlayResY: 720

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,DejaVu Sans,48,&H0000FFFF,&H000000FF,&H00000000,&H64000000,-1,0,0,0,100,100,0,0,1,3,1,2,20,20,40,1
Style: Sign,Gelasio,40,&H00FFFFFF,&H000000FF,&H00800000,&H64000000,0,1,0,0,100,100,0,0,3,2,0,8,20,20,60,1
";

    fn styled(start: &str, text: &str) -> StyledEvent {
        let script = AssScript::parse(&format!(
            "{SCRIPT}\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,{start},0:00:10.00,Default,,0,0,0,,{text}\n"
        ));
        StyledEvent::new(&script.events[0], &script)
    }

    fn runs(event: &StyledEvent) -> Vec<(&str, &RunStyle)> {
        event
            .items
            .iter()
            .filter_map(|item| match item {
                TextItem::Run(run) => Some((run.text.as_str(), &run.style)),
                TextItem::Break => None,
            })
            .collect()
    }

    #[test]
    fn tags_change_the_runs_after_them() {
        let event = styled(
            "0:00:00.00",
            r"Styled {\c&H00FF88&\bord1}coloured{\c\bord} lines{\rSign} sign{\r}!",
        );
        let runs = runs(&event);
        assert_eq!(runs.len(), 5, "{runs:?}");
        assert_eq!(runs[0].0, "Styled ");
        assert_eq!(runs[1].1.colors[0], AssColor::parse("&H0000FF88"));
        assert_eq!(runs[1].1.border_x, 1.0);
        assert_eq!(
            runs[2].1.colors[0],
            AssColor::parse("&H0000FFFF"),
            "\\c resets"
        );
        assert_eq!(runs[2].1.border_x, 3.0, "\\bord resets");
        assert_eq!(runs[3].1.font_name, "Gelasio", "\\r takes another style");
        assert_eq!(runs[4].1.font_name, "DejaVu Sans", "plain \\r the event's");
        assert_eq!(event.border_style, 1);
    }

    #[test]
    fn colours_keep_their_alpha() {
        let event = styled("0:00:00.00", r"{\1a&H80&}a{\c&HFF0000&}b{\alpha&H10&}c");
        let runs = runs(&event);
        assert_eq!(runs[1].1.colors[0], AssColor::parse("&H80FF0000"));
        assert!(runs[2].1.colors.iter().all(|color| color.alpha == 0x10));
    }

    #[test]
    fn the_first_placement_counts() {
        let event = styled("0:00:01.00", r"{\an7\pos(10,20)\an3\move(0,0,5,5)}x");
        assert_eq!(event.alignment, 7);
        assert_eq!(event.placement, Placement::At { x: 10.0, y: 20.0 });
        assert_eq!(event.anchor_at(5.0), Some(Point { x: 10.0, y: 20.0 }));
        assert!(!event.is_animated());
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
    fn breaks_and_drawings() {
        let event = styled("0:00:00.00", r"one\ntwo\Nthree{\p1}m 0 0 l 1 1{\p0}four");
        let texts: Vec<String> = event
            .items
            .iter()
            .map(|item| match item {
                TextItem::Run(run) => run.text.clone(),
                TextItem::Break => "|".to_owned(),
            })
            .collect();
        assert_eq!(
            texts,
            ["one", " ", "two", "|", "threefour"],
            "\\n is a space outside wrap style 2; drawings are skipped"
        );
    }
}
