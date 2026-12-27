//! `StyledEvent`: a dialogue event with its override tags applied: runs
//! of text, each with the style it is drawn in (with its `\t`
//! transforms and karaoke timing, resolved for a moment by
//! `ass_animation`), line breaks, and the event-wide settings
//! (alignment, position, movement, origin, fade) the first tag of each
//! kind fixes and the clip the last one sets, as libass applies them
//! (ADR 0036).

use crate::ass_color::AssColor;
use crate::ass_script::AssEvent;
use crate::ass_script::AssScript;
use crate::ass_script::AssStyle;
use crate::ass_tags;
use crate::ass_tags::AssPiece;
use crate::ass_tags::AssTag;
use crate::ass_tags::BreakKind;
use crate::ass_tags::ClipRect;
use crate::ass_tags::ColorSlot;
use crate::ass_tags::KaraokeKind;
use crate::ass_tags::Point;
use crate::ass_tags::TimeSpan;
use crate::ass_transform::Rotation;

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
    pub rotation: Rotation,
    pub karaoke: Option<Karaoke>,
    /// How much of a sweeping karaoke syllable is filled (0 to 1), once
    /// resolved for a moment.
    pub sweep: Option<f64>,
    /// `\t` transforms still to apply (cleared once resolved).
    pub transforms: Vec<Transform>,
}

/// A karaoke syllable's timing (ms from the event's start).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Karaoke {
    pub kind: KaraokeKind,
    pub start: f64,
    pub duration: f64,
}

/// A `\t` transform.
#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    /// The whole event when absent.
    pub span: Option<TimeSpan>,
    pub acceleration: f64,
    pub tags: Vec<AssTag>,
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
            rotation: Rotation {
                z: style.angle,
                ..Rotation::default()
            },
            karaoke: None,
            sweep: None,
            transforms: Vec::new(),
        }
    }

    pub fn color(&self, slot: ColorSlot) -> AssColor {
        self.colors[slot_index(slot)]
    }

    /// Applies one style tag (`base` is what resets go back to); tags
    /// that are not about a run's style are ignored.
    pub fn apply(&mut self, tag: &AssTag, base: &Self) {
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
            AssTag::RotateX(degrees) => self.rotation.x = degrees.unwrap_or(base.rotation.x),
            AssTag::RotateY(degrees) => self.rotation.y = degrees.unwrap_or(base.rotation.y),
            AssTag::RotateZ(degrees) => self.rotation.z = degrees.unwrap_or(base.rotation.z),
            AssTag::ShearX(factor) => {
                self.rotation.shear_x = factor.unwrap_or(base.rotation.shear_x);
            }
            AssTag::ShearY(factor) => {
                self.rotation.shear_y = factor.unwrap_or(base.rotation.shear_y);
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
#[expect(
    clippy::large_enum_variant,
    reason = "nearly every item is a run: boxing would add an allocation to each"
)]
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
    /// `\org`: what runs rotate about (the anchor when absent).
    pub origin: Option<Point>,
    pub clip: Option<EventClip>,
    /// `\t` transforms of the clip rectangle.
    pub clip_transforms: Vec<Transform>,
    /// Whether it makes room for other events placed by their margins
    /// (and they for it): libass leaves events with `\pos`, `\move`,
    /// `\org` or `\t` out of collisions.
    pub collides: bool,
}

/// A clip rectangle, or (inverse) its outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventClip {
    pub inverse: bool,
    pub rect: ClipRect,
}

impl StyledEvent {
    /// Applies `event`'s tags over its style in `script`.
    pub fn new(event: &AssEvent, script: &AssScript) -> Self {
        let style = script.style(&event.style);
        let mut styled = Self::empty(event, script, &style);
        let base = RunStyle::of(&style);
        let mut current = base.clone();
        let mut fixed = Fixed::default();
        let mut drawing = false;
        let mut soft_breaks = Vec::new();
        let mut karaoke_elapsed = 0.0;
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
                    let karaoke = current.karaoke;
                    // A style the script does not have resets to the
                    // event's own, as libass does.
                    current = match name.and_then(|name| script.style_strict(&name)) {
                        Some(style) => RunStyle::of(&style),
                        None => base.clone(),
                    };
                    current.karaoke = karaoke;
                }
                AssPiece::Tag(AssTag::Drawing(scale)) => drawing = scale > 0,
                AssPiece::Tag(AssTag::Karaoke(kind, centiseconds)) => {
                    let duration = centiseconds.max(0.0) * 10.0;
                    current.karaoke = Some(Karaoke {
                        kind,
                        start: karaoke_elapsed,
                        duration,
                    });
                    karaoke_elapsed += duration;
                }
                AssPiece::Tag(AssTag::Transform {
                    times,
                    acceleration,
                    tags,
                }) => {
                    styled.collides = false;
                    styled.add_transform(
                        Transform {
                            span: times,
                            acceleration,
                            tags,
                        },
                        &mut current,
                    );
                }
                AssPiece::Tag(tag) => {
                    styled.apply_event_tag(&tag, &mut fixed);
                    current.apply(&tag, &base);
                }
            }
        }
        styled.resolve_soft_breaks(&soft_breaks, &base);
        styled
    }

    /// The event with its style's settings and no text yet.
    fn empty(event: &AssEvent, script: &AssScript, style: &AssStyle) -> Self {
        let margin = |own: f64, style: f64| if own > 0.0 { own } else { style };
        Self {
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
            origin: None,
            clip: None,
            clip_transforms: Vec::new(),
            collides: true,
        }
    }

    /// `\n` breaks only with wrap style 2; elsewhere it is a space.
    fn resolve_soft_breaks(&mut self, soft_breaks: &[usize], base: &RunStyle) {
        if self.wrap_style == 2 {
            return;
        }
        // Each break takes the style of the nearest run before it, else
        // of the first after it (two passes: looking around each break
        // was quadratic in a line of breaks).
        let mut before: Vec<Option<usize>> = vec![None; self.items.len()];
        let mut last_run = None;
        for (index, item) in self.items.iter().enumerate() {
            before[index] = last_run;
            if matches!(item, TextItem::Run(_)) {
                last_run = Some(index);
            }
        }
        let mut after: Vec<Option<usize>> = vec![None; self.items.len()];
        let mut next_run = None;
        for (index, item) in self.items.iter().enumerate().rev() {
            if matches!(item, TextItem::Run(_)) {
                next_run = Some(index);
            }
            after[index] = next_run;
        }
        let mut styles = Vec::with_capacity(soft_breaks.len());
        for index in soft_breaks {
            let near = before[*index].or(after[*index]);
            let style = match near.map(|near| &self.items[near]) {
                Some(TextItem::Run(run)) => run.style.clone(),
                _ => base.clone(),
            };
            styles.push(style);
        }
        for (index, style) in soft_breaks.iter().zip(styles) {
            self.items[*index] = TextItem::Run(Run {
                text: " ".to_owned(),
                style,
            });
        }
    }

    /// A `\t` animates the following runs, and the clip if it names one.
    fn add_transform(&mut self, transform: Transform, current: &mut RunStyle) {
        if transform
            .tags
            .iter()
            .any(|tag| matches!(tag, AssTag::Clip { .. }))
        {
            self.clip_transforms.push(transform.clone());
        }
        current.transforms.push(transform);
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
                self.collides = false;
            }
            AssTag::Move { from, to, times } if !fixed.placement => {
                self.placement = Placement::Moving {
                    from: *from,
                    to: *to,
                    times: *times,
                };
                fixed.placement = true;
                self.collides = false;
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
            AssTag::Origin { x, y } if self.origin.is_none() => {
                self.origin = Some(Point { x: *x, y: *y });
                self.collides = false;
            }
            AssTag::Clip {
                inverse,
                rect: Some(rect),
            } => {
                self.clip = Some(EventClip {
                    inverse: *inverse,
                    rect: *rect,
                });
            }
            _ => {}
        }
    }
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
    fn a_reset_to_a_missing_style_is_the_events_own() {
        let script = AssScript::parse(&format!(
            "{SCRIPT}\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:00.00,0:00:10.00,Sign,{{\\bord9}}a{{\\rMissing}}b{{\\rsign}}c\n"
        ));
        let event = StyledEvent::new(&script.events[0], &script);
        let runs = runs(&event);
        assert_eq!(runs.len(), 2, "b and c share the Sign style: {runs:?}");
        assert_eq!(runs[1].0, "bc");
        assert_eq!(runs[1].1.font_name, "Gelasio", "not Default's font");
        assert_eq!(runs[1].1.border_x, 2.0, "the style's border again");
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

    #[test]
    fn soft_breaks_take_the_nearest_style() {
        let event = styled("0:00:00.00", r"\n\n{\bord3}a\n\N\n{\bord5}b\n");
        let borders: Vec<Option<f64>> = event
            .items
            .iter()
            .map(|item| match item {
                TextItem::Run(run) => Some(run.style.border_x),
                TextItem::Break => None,
            })
            .collect();
        // Leading breaks take the first run's style; the others that of
        // the run before them, past a hard break.
        assert_eq!(
            borders,
            [
                Some(3.0),
                Some(3.0),
                Some(3.0),
                Some(3.0),
                None,
                Some(3.0),
                Some(5.0),
                Some(5.0)
            ]
        );
    }

    #[test]
    fn crafted_lines_parse_in_linear_time() {
        // Unclosed braces and a line of breaks: each was quadratic.
        let braces = "{".repeat(1_000_000);
        let event = styled("0:00:00.00", &braces);
        assert_eq!(runs(&event)[0].0.len(), 1_000_000, "kept as text");
        let breaks = r"\n".repeat(200_000);
        let event = styled("0:00:00.00", &format!("{breaks}x"));
        assert_eq!(event.items.len(), 200_001);
    }
}
