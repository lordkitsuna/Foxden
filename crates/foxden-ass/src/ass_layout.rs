//! `EventLayout`: where a styled event's text goes on the screen: its
//! runs split into words, wrapped by the wrap style (smart wrapping
//! balances the lines), placed by alignment and margins or by `\pos` and
//! `\move`, in screen pixels over the video's picture (ADR 0036).
//! Measuring is the caller's (`TextMeasure`: the canvas in the browser).

use crate::ass_collisions::Bounds;
use crate::ass_tags::Point;
use crate::ass_text::Run;
use crate::ass_text::RunStyle;
use crate::ass_text::StyledEvent;
use crate::ass_text::TextItem;

/// How script pixels become screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub x: f64,
    pub y: f64,
    /// For outlines and shadows (the play resolution's, or the video's
    /// when the script does not scale them).
    pub border: f64,
    /// For `\blur` and `\be`: the picture over libass's layout
    /// resolution (`LayoutRes`, else the video's size), whatever
    /// `ScaledBorderAndShadow` says (libass's `blur_scale`).
    pub blur: f64,
    /// The picture's size on the screen.
    pub width: f64,
    pub height: f64,
}

/// What the layout needs measured.
pub trait TextMeasure {
    /// The width of `text` in `style` at `scale` (screen pixels, before
    /// `\fscx`).
    fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64;
    /// The share of a line's height above the baseline in `style`'s font.
    fn ascent_ratio(&mut self, style: &RunStyle) -> f64;
}

/// A run's text on one line.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    /// Index of the run (in the event's items) the text comes from.
    pub item: usize,
    /// Left edge, and width after `\fscx`.
    pub x: f64,
    pub width: f64,
}

/// One line of an event.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub pieces: Vec<Piece>,
    pub baseline: f64,
    pub top: f64,
    pub height: f64,
    pub left: f64,
    pub width: f64,
}

/// An event laid out at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct EventLayout {
    pub lines: Vec<Line>,
    /// The alignment's anchor (screen pixels): where runs rotate about
    /// without `\org`.
    pub anchor: Point,
}

/// A word or a space of a run, measured.
#[derive(Debug, Clone)]
struct Token {
    item: usize,
    text: String,
    width: f64,
    is_space: bool,
}

impl EventLayout {
    /// Lays `event` out as it shows at `time` (seconds).
    pub fn new(
        event: &StyledEvent,
        play_res: (f64, f64),
        scale: &Scale,
        time: f64,
        measure: &mut dyn TextMeasure,
    ) -> Self {
        let anchor = event
            .anchor_at(time)
            .map(|point| (point.x * scale.x, point.y * scale.y));
        let play_width = play_res.0;
        let column = (event.alignment - 1) % 3;
        let row = (event.alignment - 1) / 3;
        let margins = event.margins;
        let max_width = match anchor {
            Some((x, _)) => match column {
                0 => scale.width - x,
                2 => x,
                _ => 2.0 * x.min(scale.width - x),
            },
            None => (play_width - margins.left - margins.right) * scale.x,
        };
        let paragraphs = paragraphs(event, scale, measure);
        let mut lines = Vec::new();
        for paragraph in paragraphs {
            for tokens in wrap(&paragraph, max_width, event.wrap_style) {
                lines.push(line(event, &tokens, scale, measure));
            }
        }
        let (anchor_x, anchor_y) = anchor.unwrap_or_else(|| margin_anchor(event, play_res, scale));
        let total: f64 = lines.iter().map(|line| line.height).sum();
        let mut top = match row {
            0 => anchor_y - total,
            2 => anchor_y,
            _ => anchor_y - total / 2.0,
        };
        for line in &mut lines {
            line.left = match column {
                0 => anchor_x,
                2 => anchor_x - line.width,
                _ => anchor_x - line.width / 2.0,
            };
            let ascent = line.baseline;
            line.top = top;
            line.baseline = top + ascent;
            let mut x = line.left;
            for piece in &mut line.pieces {
                piece.x = x;
                x += piece.width;
            }
            top += line.height;
        }
        Self {
            lines,
            anchor: Point {
                x: anchor_x,
                y: anchor_y,
            },
        }
    }

    /// The box around the text (no outlines or shadows).
    pub fn bounds(&self) -> Option<Bounds> {
        let first = self.lines.first()?;
        let mut bounds = Bounds {
            left: first.left,
            right: first.left + first.width,
            top: first.top,
            bottom: first.top + first.height,
        };
        for line in &self.lines {
            bounds.left = bounds.left.min(line.left);
            bounds.right = bounds.right.max(line.left + line.width);
            bounds.bottom = bounds.bottom.max(line.top + line.height);
        }
        Some(bounds)
    }

    /// Moves the event down by `shift` (up when negative).
    pub fn shift(&mut self, shift: f64) {
        for line in &mut self.lines {
            line.top += shift;
            line.baseline += shift;
        }
        self.anchor.y += shift;
    }
}

/// Where the alignment puts an event placed by its margins (screen
/// pixels).
fn margin_anchor(event: &StyledEvent, play_res: (f64, f64), scale: &Scale) -> (f64, f64) {
    let (play_width, play_height) = play_res;
    let margins = event.margins;
    let x = match (event.alignment - 1) % 3 {
        0 => margins.left,
        2 => play_width - margins.right,
        _ => (margins.left + play_width - margins.right) / 2.0,
    };
    let y = match (event.alignment - 1) / 3 {
        0 => play_height - margins.vertical,
        2 => margins.vertical,
        _ => play_height / 2.0,
    };
    (x * scale.x, y * scale.y)
}

/// The run behind item `index`.
fn run(event: &StyledEvent, index: usize) -> Option<&Run> {
    match event.items.get(index)? {
        TextItem::Run(run) => Some(run),
        TextItem::Break => None,
    }
}

/// The event's words and spaces, measured, split at hard breaks.
fn paragraphs(
    event: &StyledEvent,
    scale: &Scale,
    measure: &mut dyn TextMeasure,
) -> Vec<Vec<Token>> {
    let mut paragraphs = vec![Vec::new()];
    for (index, item) in event.items.iter().enumerate() {
        let TextItem::Run(run) = item else {
            paragraphs.push(Vec::new());
            continue;
        };
        let mut rest = run.text.as_str();
        while !rest.is_empty() {
            let is_space = rest.starts_with(' ');
            let end = rest
                .find(|character: char| (character == ' ') != is_space)
                .unwrap_or(rest.len());
            let text = &rest[..end];
            let width = measure.width(&run.style, scale, text) * run.style.scale_x / 100.0;
            if let Some(paragraph) = paragraphs.last_mut() {
                paragraph.push(Token {
                    item: index,
                    text: text.to_owned(),
                    width,
                    is_space,
                });
            }
            rest = &rest[end..];
        }
    }
    paragraphs
}

/// `tokens` split into lines no wider than `max_width` by the wrap style.
fn wrap(tokens: &[Token], max_width: f64, wrap_style: u8) -> Vec<Vec<Token>> {
    if wrap_style == 2 || max_width <= 0.0 {
        return vec![tokens.to_vec()];
    }
    let from_bottom = wrap_style == 3;
    let greedy = |width: f64| -> Vec<Vec<Token>> {
        if from_bottom {
            let reversed: Vec<Token> = tokens.iter().rev().cloned().collect();
            let mut lines = greedy_lines(&reversed, width);
            for line in &mut lines {
                line.reverse();
            }
            lines.reverse();
            lines
        } else {
            greedy_lines(tokens, width)
        }
    };
    let lines = greedy(max_width);
    if wrap_style == 1 || lines.len() < 2 {
        return lines;
    }
    // Smart wrapping: the narrowest width giving as many lines.
    let count = lines.len();
    let (mut low, mut high) = (0.0, max_width);
    for _ in 0..24 {
        let middle = f64::midpoint(low, high);
        if greedy(middle).len() > count {
            low = middle;
        } else {
            high = middle;
        }
    }
    greedy(high)
}

/// Fills lines in order, breaking before a word that would overflow;
/// spaces at a break are dropped.
fn greedy_lines(tokens: &[Token], max_width: f64) -> Vec<Vec<Token>> {
    let mut lines: Vec<Vec<Token>> = vec![Vec::new()];
    let mut width = 0.0;
    let mut pending_spaces: Vec<Token> = Vec::new();
    for token in tokens {
        if token.is_space {
            pending_spaces.push(token.clone());
            continue;
        }
        let spaces: f64 = pending_spaces.iter().map(|space| space.width).sum();
        let Some(current) = lines.last_mut() else {
            break;
        };
        if !current.is_empty() && width + spaces + token.width > max_width {
            lines.push(vec![token.clone()]);
            width = token.width;
        } else {
            width += spaces + token.width;
            current.append(&mut pending_spaces);
            current.push(token.clone());
        }
        pending_spaces.clear();
    }
    lines
}

/// One line's pieces (a run's tokens joined and measured again) and
/// height; its position is set by the caller.
fn line(
    event: &StyledEvent,
    tokens: &[Token],
    scale: &Scale,
    measure: &mut dyn TextMeasure,
) -> Line {
    let mut pieces: Vec<Piece> = Vec::new();
    for token in tokens {
        match pieces.last_mut() {
            Some(piece) if piece.item == token.item => piece.text.push_str(&token.text),
            _ => pieces.push(Piece {
                text: token.text.clone(),
                item: token.item,
                x: 0.0,
                width: 0.0,
            }),
        }
    }
    let mut width = 0.0;
    let mut ascent: f64 = 0.0;
    let mut descent: f64 = 0.0;
    for piece in &mut pieces {
        let Some(run) = run(event, piece.item) else {
            continue;
        };
        piece.width = measure.width(&run.style, scale, &piece.text) * run.style.scale_x / 100.0;
        width += piece.width;
        let height = run.style.font_size * scale.y * run.style.scale_y / 100.0;
        let ratio = measure.ascent_ratio(&run.style);
        ascent = ascent.max(height * ratio);
        descent = descent.max(height * (1.0 - ratio));
    }
    if pieces.is_empty() {
        // An empty line (two breaks in a row) is as high as the style's
        // text, as in libass.
        let style = event.items.iter().find_map(|item| match item {
            TextItem::Run(run) => Some(&run.style),
            TextItem::Break => None,
        });
        if let Some(style) = style {
            let height = style.font_size * scale.y * style.scale_y / 100.0;
            ascent = height * 0.8;
            descent = height * 0.2;
        }
    }
    Line {
        pieces,
        // The ascent until the caller places the line.
        baseline: ascent,
        top: 0.0,
        height: ascent + descent,
        left: 0.0,
        width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ass_script::AssScript;

    /// Every character is as wide as the font size (screen pixels).
    struct Fixed;

    impl TextMeasure for Fixed {
        fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64 {
            #[expect(clippy::cast_precision_loss, reason = "short test strings")]
            let count = text.chars().count() as f64;
            count * style.font_size * scale.y
        }

        fn ascent_ratio(&mut self, _style: &RunStyle) -> f64 {
            0.75
        }
    }

    const SCALE: Scale = Scale {
        x: 1.0,
        y: 1.0,
        border: 1.0,
        blur: 1.0,
        width: 200.0,
        height: 100.0,
    };

    fn layout(wrap_style: u8, line: &str, time: f64) -> EventLayout {
        let script = AssScript::parse(&format!(
            "[Script Info]\nPlayResX: 200\nPlayResY: 100\nWrapStyle: {wrap_style}\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, Alignment, MarginL, MarginR, MarginV\nStyle: Default,Sans,10,2,20,20,10\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:00.00,0:00:10.00,Default,{line}\n"
        ));
        let event = StyledEvent::new(&script.events[0], &script);
        EventLayout::new(&event, (200.0, 100.0), &SCALE, time, &mut Fixed)
    }

    fn texts(layout: &EventLayout) -> Vec<String> {
        layout
            .lines
            .iter()
            .map(|line| {
                line.pieces
                    .iter()
                    .map(|piece| piece.text.as_str())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn bottom_centre_by_margins() {
        let layout = layout(0, "abc", 0.0);
        let line = &layout.lines[0];
        assert_eq!(
            (line.left, line.width),
            (85.0, 30.0),
            "centred between the margins"
        );
        assert_eq!((line.top, line.baseline, line.height), (80.0, 87.5, 10.0));
    }

    #[test]
    fn smart_wrapping_balances_lines() {
        // 16 characters fit between the margins (160 px).
        let words = "aaaa bbbb cccc dddd eeee";
        assert_eq!(
            texts(&layout(1, words, 0.0)),
            ["aaaa bbbb cccc", "dddd eeee"],
            "end of line"
        );
        assert_eq!(
            texts(&layout(0, words, 0.0)),
            ["aaaa bbbb cccc", "dddd eeee"],
            "smart: the upper line wider"
        );
        assert_eq!(
            texts(&layout(3, words, 0.0)),
            ["aaaa bbbb", "cccc dddd eeee"],
            "smart: the lower line wider"
        );
        assert_eq!(texts(&layout(2, words, 0.0)), [words], "no wrapping");
        let lines = layout(0, r"one\Ntwo", 0.0);
        assert_eq!(texts(&lines), ["one", "two"]);
        assert_eq!(lines.lines[0].top, 70.0, "the block's bottom at the margin");
    }

    #[test]
    fn positions_anchor_the_alignment() {
        let layout = layout(0, r"{\an7\pos(50,40)}ab", 0.0);
        let line = &layout.lines[0];
        assert_eq!((line.left, line.top), (50.0, 40.0));
        let moving = self::layout(0, r"{\an5\move(0,0,100,50)}ab", 5.0);
        let line = &moving.lines[0];
        assert_eq!((line.left, line.top), (40.0, 20.0), "half way, centred");
    }

    #[test]
    fn two_bottom_lines_make_room() {
        use crate::ass_collisions;
        use crate::ass_collisions::Candidate;
        use crate::ass_collisions::Direction;

        let first = layout(0, "abc", 0.0);
        let mut second = layout(0, "abcdef", 0.0);
        let candidates: Vec<Candidate> = [&first, &second]
            .iter()
            .map(|layout| Candidate {
                bounds: layout.bounds().expect("text"),
                direction: Direction::Up,
                kept: None,
            })
            .collect();
        let shifts = ass_collisions::place(&candidates);
        assert_eq!(shifts, [0.0, -10.0], "one line height up");
        second.shift(shifts[1]);
        assert_eq!(second.lines[0].top, 70.0);
        assert_eq!(second.anchor.y, 80.0, "the anchor moves too");
    }

    #[test]
    fn scale_x_widens_pieces() {
        let layout = layout(0, r"{\fscx200}ab{\fscx100}c", 0.0);
        let widths: Vec<f64> = layout.lines[0]
            .pieces
            .iter()
            .map(|piece| piece.width)
            .collect();
        assert_eq!(widths, [40.0, 10.0]);
        let xs: Vec<f64> = layout.lines[0].pieces.iter().map(|piece| piece.x).collect();
        assert_eq!(xs, [75.0, 115.0]);
    }
}
