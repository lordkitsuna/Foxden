//! `AssPiece`: an event's text split into text, line breaks and override
//! tags (`{\tag...}`), read as libass reads them: tag names matched
//! longest first, arguments up to the next `\` or inside parentheses,
//! numbers read as far as they go, unknown tags and comments skipped
//! (ADR 0036).

use crate::ass_color;
use crate::ass_color::AssColor;
use crate::ass_script;

/// One piece of an event's text.
#[derive(Debug, Clone, PartialEq)]
pub enum AssPiece {
    Text(String),
    /// `\N` (hard) or `\n` (soft: a break only with `WrapStyle` 2).
    Break(BreakKind),
    Tag(AssTag),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakKind {
    Hard,
    Soft,
}

/// Which of the four colours a tag sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSlot {
    Primary,
    Secondary,
    Outline,
    Back,
}

/// Karaoke kinds: `\k` (fill at once), `\kf`/`\K` (sweep), `\ko`
/// (outline appears at once).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KaraokeKind {
    Instant,
    Sweep,
    Outline,
}

/// A point in script pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A span of an event's time, in ms from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeSpan {
    pub start: f64,
    pub end: f64,
}

/// A clip rectangle (script pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// An override tag. `None` arguments reset to the style's value.
#[derive(Debug, Clone, PartialEq)]
pub enum AssTag {
    /// `\b`: 0 normal, 1 bold, or a weight.
    Bold(Option<u16>),
    Italic(Option<bool>),
    Underline(Option<bool>),
    StrikeOut(Option<bool>),
    Border(Option<f64>),
    BorderX(Option<f64>),
    BorderY(Option<f64>),
    Shadow(Option<f64>),
    ShadowX(Option<f64>),
    ShadowY(Option<f64>),
    Blur(Option<f64>),
    EdgeBlur(Option<f64>),
    FontName(Option<String>),
    FontSize(Option<f64>),
    ScaleX(Option<f64>),
    ScaleY(Option<f64>),
    /// `\fsc`: both scales back to the style's.
    ScaleReset,
    Spacing(Option<f64>),
    Color(ColorSlot, Option<AssColor>),
    /// `\alpha` (all four) or `\1a`-`\4a`.
    Alpha(Option<ColorSlot>, Option<u8>),
    /// Numpad alignment (`\a` converted).
    Alignment(u8),
    Position {
        x: f64,
        y: f64,
    },
    /// `\move(x1,y1,x2,y2[,t1,t2])`, times in ms from the event's start.
    Move {
        from: Point,
        to: Point,
        times: Option<TimeSpan>,
    },
    Origin {
        x: f64,
        y: f64,
    },
    /// `\fad(in,out)` in ms.
    Fade {
        fade_in: f64,
        fade_out: f64,
    },
    /// `\fade(a1,a2,a3,t1,t2,t3,t4)`.
    FadeComplex {
        alphas: [f64; 3],
        times: [f64; 4],
    },
    /// `\t([t1,t2,][accel,]tags)`.
    Transform {
        times: Option<TimeSpan>,
        acceleration: f64,
        tags: Vec<AssTag>,
    },
    RotateX(Option<f64>),
    RotateY(Option<f64>),
    RotateZ(Option<f64>),
    ShearX(Option<f64>),
    ShearY(Option<f64>),
    /// Duration in centiseconds.
    Karaoke(KaraokeKind, f64),
    WrapStyle(u8),
    /// `\r` or `\r<style>`.
    Reset(Option<String>),
    Clip {
        inverse: bool,
        rect: Option<ClipRect>,
    },
    /// `\p<scale>`: vector drawing mode (0 ends it).
    Drawing(u32),
}

/// Tag names, longest first where one is a prefix of another (libass's
/// order).
const NAMES: &[&str] = &[
    "xbord", "ybord", "xshad", "yshad", "fax", "fay", "iclip", "blur", "bord", "move", "frx",
    "fry", "frz", "fr", "fscx", "fscy", "fsc", "fsp", "fs", "fe", "fn", "alpha", "an", "a", "pos",
    "fade", "fad", "org", "t", "clip", "1c", "2c", "3c", "4c", "c", "1a", "2a", "3a", "4a", "r",
    "be", "b", "i", "kf", "K", "ko", "kt", "k", "shad", "s", "u", "pbo", "p", "q",
];

/// Splits `text` into pieces.
pub fn parse(text: &str) -> Vec<AssPiece> {
    let mut pieces = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    // Once no `}` is left none comes back: a line of unclosed `{` would
    // otherwise search to its end for each one.
    let mut closes_left = true;
    while let Some(character) = rest.chars().next() {
        let close = if character == '{' && closes_left {
            let found = rest.find('}');
            closes_left = found.is_some();
            found
        } else {
            None
        };
        if let Some(close) = close {
            flush(&mut plain, &mut pieces);
            for tag in parse_block(&rest[1..close]) {
                pieces.push(AssPiece::Tag(tag));
            }
            rest = &rest[close + 1..];
            continue;
        }
        if let Some(escaped) = rest.strip_prefix('\\') {
            let (handled, piece) = match escaped.chars().next() {
                Some('N') => (true, Some(AssPiece::Break(BreakKind::Hard))),
                Some('n') => (true, Some(AssPiece::Break(BreakKind::Soft))),
                Some('h') => {
                    plain.push('\u{a0}');
                    (true, None)
                }
                _ => (false, None),
            };
            if handled {
                if let Some(piece) = piece {
                    flush(&mut plain, &mut pieces);
                    pieces.push(piece);
                }
                rest = &escaped[1..];
                continue;
            }
        }
        plain.push(character);
        rest = &rest[character.len_utf8()..];
    }
    flush(&mut plain, &mut pieces);
    pieces
}

fn flush(plain: &mut String, pieces: &mut Vec<AssPiece>) {
    if !plain.is_empty() {
        pieces.push(AssPiece::Text(std::mem::take(plain)));
    }
}

/// The tags of an override block (the text between `{` and `}`).
pub fn parse_block(block: &str) -> Vec<AssTag> {
    tags_of(block, Nesting::Block)
}

/// Where tags are read: a `\t` inside a `\t` is ignored, as libass
/// ignores it; nesting them would otherwise recurse once per level, and a
/// line of nested `\t(` would overflow the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nesting {
    Block,
    Transform,
}

fn tags_of(block: &str, nesting: Nesting) -> Vec<AssTag> {
    let mut tags = Vec::new();
    let mut rest = block;
    while let Some(start) = rest.find('\\') {
        rest = &rest[start + 1..];
        let Some(name) = NAMES.iter().find(|name| rest.starts_with(**name)) else {
            continue;
        };
        rest = &rest[name.len()..];
        let argument;
        if let Some(inner) = rest.trim_start().strip_prefix('(') {
            let close = matching_parenthesis(inner);
            argument = Argument::List(&inner[..close]);
            rest = inner.get(close + 1..).unwrap_or_default();
        } else {
            let end = rest.find('\\').unwrap_or(rest.len());
            argument = Argument::Plain(rest[..end].trim());
            rest = &rest[end..];
        }
        if *name == "t" && nesting == Nesting::Transform {
            continue;
        }
        if let Some(tag) = make_tag(name, argument) {
            tags.push(tag);
        }
    }
    tags
}

/// Where the parenthesis opened before `text` closes (nesting counted),
/// or the end.
fn matching_parenthesis(text: &str) -> usize {
    let mut depth = 0_u32;
    for (index, character) in text.char_indices() {
        match character {
            '(' => depth += 1,
            ')' if depth == 0 => return index,
            ')' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

/// A tag's argument: plain (`\bord2`) or a parenthesized list.
#[derive(Debug, Clone, Copy)]
enum Argument<'a> {
    Plain(&'a str),
    List(&'a str),
}

impl<'a> Argument<'a> {
    fn text(self) -> &'a str {
        match self {
            Self::Plain(text) | Self::List(text) => text.trim(),
        }
    }

    fn number(self) -> Option<f64> {
        leading_number(self.text())
    }

    fn numbers(self) -> Vec<f64> {
        self.text().split(',').filter_map(leading_number).collect()
    }

    /// `\i`, `\u`, `\s`: 0 or 1 (`argtoi32`, truncated); other values
    /// reset to the style's, as in libass.
    fn flag(self) -> Option<bool> {
        let value = self.number()?.trunc();
        if value == 0.0 {
            Some(false)
        } else if value == 1.0 {
            Some(true)
        } else {
            None
        }
    }
}

fn make_tag(name: &str, argument: Argument<'_>) -> Option<AssTag> {
    match name {
        "b" | "i" | "u" | "s" | "bord" | "xbord" | "ybord" | "shad" | "xshad" | "yshad"
        | "blur" | "be" | "fn" | "fs" | "fscx" | "fscy" | "fsc" | "fsp" | "c" | "1c" | "2c"
        | "3c" | "4c" | "alpha" | "1a" | "2a" | "3a" | "4a" => style_tag(name, argument),
        _ => layout_tag(name, argument),
    }
}

/// Tags that change how the following text looks.
fn style_tag(name: &str, argument: Argument<'_>) -> Option<AssTag> {
    let number = argument.number();
    Some(match name {
        "b" => AssTag::Bold(number.and_then(bold_weight)),
        "i" => AssTag::Italic(argument.flag()),
        "u" => AssTag::Underline(argument.flag()),
        "s" => AssTag::StrikeOut(argument.flag()),
        "bord" => AssTag::Border(number.map(|value| value.max(0.0))),
        "xbord" => AssTag::BorderX(number.map(|value| value.max(0.0))),
        "ybord" => AssTag::BorderY(number.map(|value| value.max(0.0))),
        // libass holds `\shad` at 0 or more, not `\xshad` and `\yshad`.
        "shad" => AssTag::Shadow(number.map(|value| value.max(0.0))),
        "xshad" => AssTag::ShadowX(number),
        "yshad" => AssTag::ShadowY(number),
        // libass's limits (`BLUR_MAX_RADIUS`, `MAX_BE`).
        "blur" => AssTag::Blur(number.map(|value| value.clamp(0.0, 100.0))),
        "be" => AssTag::EdgeBlur(number.map(|value| value.clamp(0.0, 127.0))),
        "fn" => {
            let font = argument.text();
            AssTag::FontName((!font.is_empty() && font != "0").then(|| font.to_owned()))
        }
        "fs" => AssTag::FontSize(number.filter(|size| *size > 0.0)),
        "fscx" => AssTag::ScaleX(number.map(|value| value.max(0.0))),
        "fscy" => AssTag::ScaleY(number.map(|value| value.max(0.0))),
        "fsc" => AssTag::ScaleReset,
        "fsp" => AssTag::Spacing(number),
        "c" | "1c" | "2c" | "3c" | "4c" => {
            let text = argument.text();
            let color = (!text.is_empty()).then(|| AssColor::parse(text));
            AssTag::Color(slot(name), color)
        }
        "alpha" | "1a" | "2a" | "3a" | "4a" => {
            let text = argument.text();
            let alpha = (!text.is_empty()).then(|| ass_color::parse_alpha(text));
            let which = (name != "alpha").then(|| slot(name));
            AssTag::Alpha(which, alpha)
        }
        _ => return None,
    })
}

/// Tags that place, animate or otherwise change the event.
fn layout_tag(name: &str, argument: Argument<'_>) -> Option<AssTag> {
    let number = argument.number();
    Some(match name {
        "an" => AssTag::Alignment(
            number
                .and_then(numpad)
                .filter(|value| (1..=9).contains(value))?,
        ),
        "a" => {
            // libass takes 1 to 11 and reads VSFilter's \a4 and \a8 (no
            // column) as \a5.
            let legacy = numpad(number?).filter(|value| (1..=11).contains(value))?;
            let legacy = if legacy & 3 == 0 { 5 } else { legacy };
            AssTag::Alignment(ass_script::legacy_alignment(legacy))
        }
        "pos" | "org" => {
            let values = argument.numbers();
            let (x, y) = (*values.first()?, *values.get(1)?);
            if name == "pos" {
                AssTag::Position { x, y }
            } else {
                AssTag::Origin { x, y }
            }
        }
        "move" => movement(&argument.numbers())?,
        "fad" | "fade" => fade(argument.numbers())?,
        "t" => transform(argument.text())?,
        "frx" => AssTag::RotateX(number),
        "fry" => AssTag::RotateY(number),
        "fr" | "frz" => AssTag::RotateZ(number),
        "fax" => AssTag::ShearX(number),
        "fay" => AssTag::ShearY(number),
        // Without an argument a syllable lasts 100 centiseconds (libass).
        "k" => AssTag::Karaoke(KaraokeKind::Instant, number.unwrap_or(100.0)),
        "kf" | "K" => AssTag::Karaoke(KaraokeKind::Sweep, number.unwrap_or(100.0)),
        "ko" => AssTag::Karaoke(KaraokeKind::Outline, number.unwrap_or(100.0)),
        "q" => AssTag::WrapStyle(number.and_then(numpad).filter(|style| *style <= 3)?),
        "r" => {
            let style = argument.text();
            AssTag::Reset((!style.is_empty()).then(|| style.to_owned()))
        }
        "clip" | "iclip" => clip(name == "iclip", &argument.numbers()),
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "drawing scales are small whole numbers"
        )]
        "p" => AssTag::Drawing(number.unwrap_or(0.0).max(0.0) as u32),
        // `\fe` (encoding), `\kt`, `\pbo`: nothing to draw.
        _ => return None,
    })
}

/// `\move(x1,y1,x2,y2[,t1,t2])`.
fn movement(values: &[f64]) -> Option<AssTag> {
    let times = (values.len() >= 6).then(|| TimeSpan {
        start: values[4],
        end: values[5],
    });
    if values.len() < 4 {
        return None;
    }
    Some(AssTag::Move {
        from: Point {
            x: values[0],
            y: values[1],
        },
        to: Point {
            x: values[2],
            y: values[3],
        },
        times,
    })
}

/// `\clip` and `\iclip`: a rectangle, or (vector clips) none.
fn clip(inverse: bool, values: &[f64]) -> AssTag {
    let rect = (values.len() == 4).then(|| ClipRect {
        left: values[0].min(values[2]),
        top: values[1].min(values[3]),
        right: values[0].max(values[2]),
        bottom: values[1].max(values[3]),
    });
    AssTag::Clip { inverse, rect }
}

fn slot(name: &str) -> ColorSlot {
    match name.as_bytes().first() {
        Some(b'2') => ColorSlot::Secondary,
        Some(b'3') => ColorSlot::Outline,
        Some(b'4') => ColorSlot::Back,
        _ => ColorSlot::Primary,
    }
}

/// `\b`'s argument (`argtoi32`, truncated): 0 and 1 normal and bold,
/// 100 or more a weight; other values reset to the style's, as in
/// libass.
fn bold_weight(value: f64) -> Option<u16> {
    let value = value.trunc();
    if value == 0.0 {
        return Some(400);
    }
    if value == 1.0 {
        return Some(700);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to font weights"
    )]
    let weight = value.min(1000.0) as u16;
    (value >= 100.0).then_some(weight)
}

fn numpad(value: f64) -> Option<u8> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be a small whole number"
    )]
    (value.fract() == 0.0 && (0.0..=255.0).contains(&value)).then_some(value as u8)
}

fn fade(values: Vec<f64>) -> Option<AssTag> {
    match values.as_slice() {
        [fade_in, fade_out] => Some(AssTag::Fade {
            fade_in: *fade_in,
            fade_out: *fade_out,
        }),
        [a1, a2, a3, t1, t2, t3, t4] => Some(AssTag::FadeComplex {
            alphas: [*a1, *a2, *a3],
            times: [*t1, *t2, *t3, *t4],
        }),
        _ => None,
    }
}

/// `\t`'s argument: up to three numbers, then the tags.
fn transform(text: &str) -> Option<AssTag> {
    let tags_start = text.find('\\')?;
    let numbers: Vec<f64> = text[..tags_start]
        .split(',')
        .filter_map(leading_number)
        .collect();
    let (times, acceleration) = match numbers.as_slice() {
        [] => (None, 1.0),
        [acceleration] => (None, *acceleration),
        [start, end] => (
            Some(TimeSpan {
                start: *start,
                end: *end,
            }),
            1.0,
        ),
        [start, end, acceleration, ..] => (
            Some(TimeSpan {
                start: *start,
                end: *end,
            }),
            *acceleration,
        ),
    };
    Some(AssTag::Transform {
        times,
        acceleration,
        tags: tags_of(&text[tags_start..], Nesting::Transform),
    })
}

/// The number `text` starts with (`2.5px` is 2.5), as libass reads it.
pub fn leading_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits_start = end;
    let mut seen_point = false;
    while let Some(byte) = bytes.get(end) {
        match byte {
            b'0'..=b'9' => end += 1,
            b'.' if !seen_point => {
                seen_point = true;
                end += 1;
            }
            _ => break,
        }
    }
    if end == digits_start {
        return None;
    }
    text[..end].trim_end_matches('.').parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_breaks_and_blocks() {
        let pieces = parse(r"Hi\Nthere{\b1\c&H00FF00&}bold\h!{ a comment }\n");
        assert_eq!(
            pieces,
            vec![
                AssPiece::Text("Hi".to_owned()),
                AssPiece::Break(BreakKind::Hard),
                AssPiece::Text("there".to_owned()),
                AssPiece::Tag(AssTag::Bold(Some(700))),
                AssPiece::Tag(AssTag::Color(
                    ColorSlot::Primary,
                    Some(AssColor::parse("&H00FF00&"))
                )),
                AssPiece::Text("bold\u{a0}!".to_owned()),
                AssPiece::Break(BreakKind::Soft),
            ]
        );
        assert_eq!(
            parse(r"a {unclosed"),
            vec![AssPiece::Text("a {unclosed".to_owned())]
        );
    }

    #[test]
    fn names_match_longest_first() {
        let tags = parse_block(
            r"\fscx120\fsc\fs30\fsp2\fn Gelasio\fad(200,300)\an7\a6\bord0\blur1.5\be1\3c&HFF&\1a&H80&\alpha\kf50\K20\ko5\k10",
        );
        assert_eq!(
            tags,
            vec![
                AssTag::ScaleX(Some(120.0)),
                AssTag::ScaleReset,
                AssTag::FontSize(Some(30.0)),
                AssTag::Spacing(Some(2.0)),
                AssTag::FontName(Some("Gelasio".to_owned())),
                AssTag::Fade {
                    fade_in: 200.0,
                    fade_out: 300.0
                },
                AssTag::Alignment(7),
                AssTag::Alignment(8),
                AssTag::Border(Some(0.0)),
                AssTag::Blur(Some(1.5)),
                AssTag::EdgeBlur(Some(1.0)),
                AssTag::Color(ColorSlot::Outline, Some(AssColor::parse("&HFF&"))),
                AssTag::Alpha(Some(ColorSlot::Primary), Some(0x80)),
                AssTag::Alpha(None, None),
                AssTag::Karaoke(KaraokeKind::Sweep, 50.0),
                AssTag::Karaoke(KaraokeKind::Sweep, 20.0),
                AssTag::Karaoke(KaraokeKind::Outline, 5.0),
                AssTag::Karaoke(KaraokeKind::Instant, 10.0),
            ]
        );
    }

    #[test]
    fn positions_moves_and_transforms() {
        let tags = parse_block(
            r"\pos(640,360)\move(10,20,30,40)\move(1,2,3,4,100,900)\org(5, 6)\t(0,500,2,\frz30\c&H0000FF&)\t(\fscx50)\clip(30,40,10,20)\iclip(1,2)\fad(1)",
        );
        assert_eq!(
            tags,
            vec![
                AssTag::Position { x: 640.0, y: 360.0 },
                AssTag::Move {
                    from: Point { x: 10.0, y: 20.0 },
                    to: Point { x: 30.0, y: 40.0 },
                    times: None
                },
                AssTag::Move {
                    from: Point { x: 1.0, y: 2.0 },
                    to: Point { x: 3.0, y: 4.0 },
                    times: Some(TimeSpan {
                        start: 100.0,
                        end: 900.0
                    })
                },
                AssTag::Origin { x: 5.0, y: 6.0 },
                AssTag::Transform {
                    times: Some(TimeSpan {
                        start: 0.0,
                        end: 500.0
                    }),
                    acceleration: 2.0,
                    tags: vec![
                        AssTag::RotateZ(Some(30.0)),
                        AssTag::Color(ColorSlot::Primary, Some(AssColor::parse("&H0000FF&")))
                    ]
                },
                AssTag::Transform {
                    times: None,
                    acceleration: 1.0,
                    tags: vec![AssTag::ScaleX(Some(50.0))]
                },
                AssTag::Clip {
                    inverse: false,
                    rect: Some(ClipRect {
                        left: 10.0,
                        top: 20.0,
                        right: 30.0,
                        bottom: 40.0
                    })
                },
                AssTag::Clip {
                    inverse: true,
                    rect: None
                },
            ],
            "a one-number \\fad is dropped"
        );
    }

    #[test]
    fn resets_and_numbers() {
        assert_eq!(
            parse_block(r"\rSign\r\b\i1\b900\q2\p1\p0"),
            vec![
                AssTag::Reset(Some("Sign".to_owned())),
                AssTag::Reset(None),
                AssTag::Bold(None),
                AssTag::Italic(Some(true)),
                AssTag::Bold(Some(900)),
                AssTag::WrapStyle(2),
                AssTag::Drawing(1),
                AssTag::Drawing(0),
            ]
        );
        assert_eq!(
            parse_block(r"\a4\a8\a9\a0"),
            vec![
                AssTag::Alignment(7),
                AssTag::Alignment(7),
                AssTag::Alignment(4),
            ],
            "SSA alignments as libass reads them"
        );
        assert_eq!(
            parse_block(r"\b2\b-1\i2\u1\s0\shad-2\xshad-2\k\kf"),
            vec![
                AssTag::Bold(None),
                AssTag::Bold(None),
                AssTag::Italic(None),
                AssTag::Underline(Some(true)),
                AssTag::StrikeOut(Some(false)),
                AssTag::Shadow(Some(0.0)),
                AssTag::ShadowX(Some(-2.0)),
                AssTag::Karaoke(KaraokeKind::Instant, 100.0),
                AssTag::Karaoke(KaraokeKind::Sweep, 100.0),
            ],
            "libass's invalid values reset, \\shad is not negative, \\k is 1 s"
        );
        assert_eq!(leading_number("2.5px"), Some(2.5));
        assert_eq!(leading_number("-3"), Some(-3.0));
        assert_eq!(leading_number("4."), Some(4.0));
        assert_eq!(leading_number("x"), None);
    }

    #[test]
    fn hostile_tags_are_bounded() {
        let nested = format!("{}\\bord2{}", r"\t(".repeat(100_000), ")".repeat(100_000));
        let tags = parse_block(&nested);
        let [AssTag::Transform { tags: inner, .. }] = tags.as_slice() else {
            panic!("one transform: {tags:?}");
        };
        assert!(
            inner
                .iter()
                .all(|tag| !matches!(tag, AssTag::Transform { .. })),
            "no transform inside a transform"
        );
        assert_eq!(
            parse_block(r"\blur5000\be99999"),
            vec![AssTag::Blur(Some(100.0)), AssTag::EdgeBlur(Some(127.0))],
            "libass's limits"
        );
    }
}
