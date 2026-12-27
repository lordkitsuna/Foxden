//! `AssScript`: an ASS/SSA subtitle script read as libass reads it: the
//! `[Script Info]` values the renderer needs, the styles and the dialogue
//! events, each section's fields named by its `Format:` line (ADR 0036).

use crate::ass_color::AssColor;

/// libass's play resolution when a script names neither.
const DEFAULT_PLAY_RES_X: f64 = 384.0;
const DEFAULT_PLAY_RES_Y: f64 = 288.0;

/// A parsed script.
#[derive(Debug, Clone, PartialEq)]
pub struct AssScript {
    pub play_res_x: f64,
    pub play_res_y: f64,
    /// `WrapStyle`: 0 smart (upper line wider), 1 end of line, 2 none, 3
    /// smart (lower line wider).
    pub wrap_style: u8,
    /// Whether outlines and shadows scale with the play resolution.
    pub scaled_border_and_shadow: bool,
    pub styles: Vec<AssStyle>,
    /// Dialogue events in file order.
    pub events: Vec<AssEvent>,
}

/// A style (`Style:` line).
#[derive(Debug, Clone, PartialEq)]
pub struct AssStyle {
    pub name: String,
    pub font_name: String,
    pub font_size: f64,
    pub primary: AssColor,
    pub secondary: AssColor,
    pub outline: AssColor,
    pub back: AssColor,
    /// Font weight: 400 normal, 700 bold, or the weight a script names.
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strike_out: bool,
    /// Percent.
    pub scale_x: f64,
    pub scale_y: f64,
    pub spacing: f64,
    /// Degrees, counterclockwise.
    pub angle: f64,
    /// 1 outline and shadow, 3 an opaque box.
    pub border_style: u8,
    pub outline_width: f64,
    pub shadow: f64,
    /// Numpad alignment (1 bottom left ... 9 top right).
    pub alignment: u8,
    pub margin_left: f64,
    pub margin_right: f64,
    pub margin_vertical: f64,
}

impl Default for AssStyle {
    /// What the fields a `Style:` line leaves out keep (libass zeroes
    /// them; see `libass_default` for the style of a missing name).
    fn default() -> Self {
        Self {
            name: "Default".to_owned(),
            font_name: "Arial".to_owned(),
            font_size: 18.0,
            primary: AssColor::from_value(0x00FF_FFFF),
            secondary: AssColor::from_value(0x0000_FFFF),
            outline: AssColor::from_value(0),
            back: AssColor::from_value(0x0000_0000),
            weight: 400,
            italic: false,
            underline: false,
            strike_out: false,
            scale_x: 100.0,
            scale_y: 100.0,
            spacing: 0.0,
            angle: 0.0,
            border_style: 1,
            outline_width: 2.0,
            shadow: 2.0,
            alignment: 2,
            margin_left: 20.0,
            margin_right: 20.0,
            margin_vertical: 20.0,
        }
    }
}

impl AssStyle {
    /// The style libass gives every track (`set_default_style`), which
    /// events of a missing style take when the script has no `Default`:
    /// cyan secondary, a half transparent back, a 3-pixel shadow and the
    /// font weight 200 its `Bold` value means there.
    fn libass_default() -> Self {
        Self {
            secondary: AssColor::from_value(0x00FF_FF00),
            back: AssColor::from_value(0x8000_0000),
            weight: 200,
            shadow: 3.0,
            ..Self::default()
        }
    }
}

/// A dialogue event (`Dialogue:` line).
#[derive(Debug, Clone, PartialEq)]
pub struct AssEvent {
    pub layer: i32,
    /// Seconds.
    pub start: f64,
    pub end: f64,
    pub style: String,
    /// Margins the event sets (0 keeps the style's).
    pub margin_left: f64,
    pub margin_right: f64,
    pub margin_vertical: f64,
    /// The text with its override tags.
    pub text: String,
}

/// The section being read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Info,
    Styles,
    Events,
    Other,
}

impl AssScript {
    /// Reads `text`; lines it does not understand are skipped.
    pub fn parse(text: &str) -> Self {
        let mut script = Self {
            play_res_x: 0.0,
            play_res_y: 0.0,
            wrap_style: 0,
            scaled_border_and_shadow: true,
            styles: Vec::new(),
            events: Vec::new(),
        };
        let mut section = Section::Other;
        let mut is_ssa = false;
        let mut style_format: Vec<String> = Vec::new();
        let mut event_format: Vec<String> = Vec::new();
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.starts_with('[') {
                section = match line.to_ascii_lowercase().as_str() {
                    "[script info]" => Section::Info,
                    "[v4 styles]" => {
                        is_ssa = true;
                        Section::Styles
                    }
                    "[v4+ styles]" | "[v4 styles+]" => Section::Styles,
                    "[events]" => Section::Events,
                    _ => Section::Other,
                };
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim_start();
            match (section, key.trim()) {
                (Section::Info, key) => script.read_info(key, value),
                (Section::Styles | Section::Events, "Format") => {
                    let fields = value
                        .split(',')
                        .map(|field| field.trim().to_owned())
                        .collect();
                    if section == Section::Styles {
                        style_format = fields;
                    } else {
                        event_format = fields;
                    }
                }
                (Section::Styles, "Style") => {
                    script.styles.push(read_style(&style_format, value, is_ssa));
                }
                (Section::Events, "Dialogue") => {
                    if let Some(event) = read_event(&event_format, value) {
                        script.events.push(event);
                    }
                }
                _ => {}
            }
        }
        script.complete_play_res();
        script
    }

    /// An event's style, as libass's `ass_lookup_style` finds it: the
    /// last style named `name` exactly (leading `*`s dropped, `Default`
    /// in any case read as `Default`), else the script's default style.
    pub fn style(&self, name: &str) -> AssStyle {
        let name = name.trim_start_matches('*');
        let name = if name.eq_ignore_ascii_case("Default") {
            "Default"
        } else {
            name
        };
        self.style_strict(name)
            .unwrap_or_else(|| self.default_style())
    }

    /// The style `\r` names, as libass's `lookup_style_strict` finds it:
    /// the last named `name` exactly; `None` (the event's own style then)
    /// when there is none.
    pub fn style_strict(&self, name: &str) -> Option<AssStyle> {
        self.styles
            .iter()
            .rev()
            .find(|style| style.name == name)
            .cloned()
    }

    /// libass's `default_style`: the last style named `Default`, else
    /// the style libass gives every track (`set_default_style`).
    fn default_style(&self) -> AssStyle {
        self.style_strict("Default")
            .unwrap_or_else(AssStyle::libass_default)
    }

    fn read_info(&mut self, key: &str, value: &str) {
        let number = || value.trim().parse::<f64>().ok();
        match key {
            "PlayResX" => self.play_res_x = number().unwrap_or(0.0),
            "PlayResY" => self.play_res_y = number().unwrap_or(0.0),
            "WrapStyle" => {
                self.wrap_style = value
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|style| *style <= 3)
                    .unwrap_or(0);
            }
            "ScaledBorderAndShadow" => {
                self.scaled_border_and_shadow =
                    value.trim().eq_ignore_ascii_case("yes") || value.trim() == "1";
            }
            _ => {}
        }
    }

    /// libass's rule for a missing play resolution.
    fn complete_play_res(&mut self) {
        let (x, y) = (self.play_res_x, self.play_res_y);
        (self.play_res_x, self.play_res_y) = match (x > 0.0, y > 0.0) {
            (true, true) => (x, y),
            (false, false) => (DEFAULT_PLAY_RES_X, DEFAULT_PLAY_RES_Y),
            (true, false) if (x - 1280.0).abs() < f64::EPSILON => (x, 1024.0),
            (true, false) => (x, x * 3.0 / 4.0),
            (false, true) if (y - 1024.0).abs() < f64::EPSILON => (1280.0, y),
            (false, true) => (y * 4.0 / 3.0, y),
        };
    }
}

/// `value`'s fields by `format`'s names; the last takes the rest.
fn fields<'a>(format: &'a [String], value: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut parts = value.splitn(format.len().max(1), ',');
    let mut named = Vec::new();
    for name in format {
        let Some(part) = parts.next() else {
            break;
        };
        named.push((name.as_str(), part));
    }
    named
}

fn read_style(format: &[String], value: &str, is_ssa: bool) -> AssStyle {
    let mut style = AssStyle::default();
    let flag = |text: &str| text.trim().parse::<i32>().is_ok_and(|value| value != 0);
    let number = |text: &str, default: f64| text.trim().parse::<f64>().unwrap_or(default);
    let mut alpha_level = 0;
    for (name, field) in fields(format, value) {
        match name {
            // libass drops leading `*`s; a style without a name is
            // `Default`.
            "Name" => {
                let name = field.trim().trim_start_matches('*');
                style.name = if name.is_empty() { "Default" } else { name }.to_owned();
            }
            "Fontname" => style.font_name = field.trim().trim_start_matches('@').to_owned(),
            "Fontsize" => style.font_size = number(field, style.font_size),
            "PrimaryColour" => style.primary = AssColor::parse(field),
            "SecondaryColour" => style.secondary = AssColor::parse(field),
            // SSA's `TertiaryColour` is not read: libass outlines SSA
            // text in its `BackColour`.
            "OutlineColour" => style.outline = AssColor::parse(field),
            "BackColour" => {
                style.back = AssColor::parse(field);
                if is_ssa {
                    style.outline = style.back;
                }
            }
            "AlphaLevel" => alpha_level = field.trim().parse::<i64>().unwrap_or(0),
            "Bold" => style.weight = weight(field),
            "Italic" => style.italic = flag(field),
            "Underline" => style.underline = flag(field),
            "StrikeOut" => style.strike_out = flag(field),
            "ScaleX" => style.scale_x = number(field, 100.0).max(0.0),
            "ScaleY" => style.scale_y = number(field, 100.0).max(0.0),
            // libass holds a style's spacing at 0 or more (`\fsp` may
            // still be negative).
            "Spacing" => style.spacing = number(field, 0.0).max(0.0),
            "Angle" => style.angle = number(field, 0.0),
            "BorderStyle" => style.border_style = if number(field, 1.0) >= 3.0 { 3 } else { 1 },
            "Outline" => style.outline_width = number(field, 2.0).max(0.0),
            "Shadow" => style.shadow = number(field, 2.0).max(0.0),
            "Alignment" => {
                let raw = field.trim().parse::<u8>().unwrap_or(2);
                style.alignment = if is_ssa {
                    // libass's VSFilter compatibility for the two values
                    // SSA leaves without a column.
                    let raw = match raw {
                        8 => 3,
                        4 => 11,
                        other => other,
                    };
                    legacy_alignment(raw)
                } else {
                    raw.clamp(1, 9)
                };
            }
            "MarginL" => style.margin_left = number(field, 0.0),
            "MarginR" => style.margin_right = number(field, 0.0),
            "MarginV" => style.margin_vertical = number(field, 0.0),
            _ => {}
        }
    }
    if is_ssa {
        // `set_style_alpha`: SSA's `AlphaLevel` for the text and its
        // outline, a half transparent back.
        let alpha = u8::try_from(alpha_level.clamp(0, 255)).unwrap_or(u8::MAX);
        style.primary = style.primary.with_alpha(alpha);
        style.secondary = style.secondary.with_alpha(alpha);
        style.outline = style.outline.with_alpha(alpha);
        style.back = style.back.with_alpha(0x80);
    }
    style
}

/// A style's `Bold`: libass reads any value other than 0 as bold
/// (`Bold = !!Bold`); weights come only from `\b` tags.
fn weight(field: &str) -> u16 {
    match field.trim().parse::<i32>() {
        Ok(0) | Err(_) => 400,
        Ok(_) => 700,
    }
}

/// SSA's alignment (1-3 bottom, +4 top, +8 middle) as numpad.
pub fn legacy_alignment(value: u8) -> u8 {
    let column = match value & 3 {
        0 => 2,
        column => column,
    };
    match value & 12 {
        4 => column + 6,
        8 => column + 3,
        _ => column,
    }
}

fn read_event(format: &[String], value: &str) -> Option<AssEvent> {
    let mut event = AssEvent {
        layer: 0,
        start: 0.0,
        end: 0.0,
        style: String::new(),
        margin_left: 0.0,
        margin_right: 0.0,
        margin_vertical: 0.0,
        text: String::new(),
    };
    let mut timed = (false, false);
    let number = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    for (name, field) in fields(format, value) {
        match name {
            "Layer" => event.layer = field.trim().parse().unwrap_or(0),
            "Start" => {
                event.start = parse_time(field)?;
                timed.0 = true;
            }
            "End" => {
                event.end = parse_time(field)?;
                timed.1 = true;
            }
            "Style" => event.style = field.trim().to_owned(),
            "MarginL" => event.margin_left = number(field),
            "MarginR" => event.margin_right = number(field),
            "MarginV" => event.margin_vertical = number(field),
            "Text" => event.text = field.to_owned(),
            _ => {}
        }
    }
    (timed == (true, true)).then_some(event)
}

/// `H:MM:SS.cc` in seconds.
pub fn parse_time(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        seconds = seconds * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    Some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "\u{feff}[Script Info]\r
ScriptType: v4.00+\r
PlayResX: 1280\r
WrapStyle: 2\r
ScaledBorderAndShadow: no\r
\r
[V4+ Styles]\r
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\r
Style: Default,DejaVu Sans,48,&H0000FFFF,&H000000FF,&H00000000,&H64000000,-1,0,0,0,100,100,0,0,1,3,1,2,20,20,40,1\r
Style: Sign,@Gelasio,40,&H00FFFFFF,&H000000FF,&H00800000,&H64000000,0,1,0,0,90,100,2,0,3,2,0,8,20,30,60,1\r
\r
[Events]\r
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r
Comment: 0,0:00:00.00,0:00:05.00,Default,,0,0,0,,a comment\r
Dialogue: 1,0:00:00.50,0:01:02.25,Sign,,0,0,15,,HARBOUR, MARKET\r
Dialogue: 0,bad,0:00:02.00,Default,,0,0,0,,untimed\r
";

    #[test]
    fn scripts_read_with_their_formats() {
        let script = AssScript::parse(SCRIPT);
        assert_eq!(
            (script.play_res_x, script.play_res_y),
            (1280.0, 1024.0),
            "libass's rule for a missing PlayResY"
        );
        assert_eq!(script.wrap_style, 2);
        assert!(!script.scaled_border_and_shadow);
        assert_eq!(script.styles.len(), 2);
        let sign = script.style("Sign");
        assert_eq!(sign.font_name, "Gelasio", "vertical-font marks dropped");
        assert_eq!(
            (sign.weight, sign.italic, sign.border_style, sign.alignment),
            (400, true, 3, 8)
        );
        assert_eq!(
            (sign.scale_x, sign.spacing, sign.margin_right),
            (90.0, 2.0, 30.0)
        );
        assert_eq!(script.style("Default").weight, 700);
        assert_eq!(script.style("missing").name, "Default");
        assert_eq!(
            script.style("sign").font_name,
            "DejaVu Sans",
            "names match in their case, as in libass"
        );
        assert_eq!(script.style("default").font_name, "DejaVu Sans");
        assert_eq!(
            script.events.len(),
            1,
            "comments and untimed lines are skipped"
        );
        let event = &script.events[0];
        assert_eq!((event.layer, event.start, event.end), (1, 0.5, 62.25));
        assert_eq!(event.text, "HARBOUR, MARKET", "the text keeps its commas");
        assert_eq!(event.margin_vertical, 15.0);
    }

    #[test]
    fn styles_are_found_as_libass_finds_them() {
        let script = AssScript::parse(
            "[V4+ Styles]\nFormat: Name, Fontname, Bold, Spacing\n\
             Style: Sign,First,600,-2\nStyle: *Sign,Second,0,1\n",
        );
        let sign = script.style("Sign");
        assert_eq!(sign.font_name, "Second", "the last of a name wins");
        assert_eq!(script.style_strict("Missing"), None);
        let first = &script.styles[0];
        assert_eq!(first.weight, 700, "any Bold other than 0 is bold");
        assert_eq!(first.spacing, 0.0, "style spacing is not negative");
        let fallback = script.style("Missing");
        assert_eq!(
            (
                fallback.font_name.as_str(),
                fallback.weight,
                fallback.shadow
            ),
            ("Arial", 200, 3.0),
            "no Default style: libass's own"
        );
        assert_eq!(fallback.back.alpha, 0x80);
    }

    #[test]
    fn ssa_styles_outline_in_their_back_colour() {
        let script = AssScript::parse(
            "[V4 Styles]\nFormat: Name, PrimaryColour, TertiaryColour, BackColour, Alignment, AlphaLevel\n\
             Style: Default,16777215,255,65280,8,16\n",
        );
        let style = script.style("Default");
        assert_eq!(
            style.outline,
            AssColor::parse("&H1000FF00"),
            "the back colour"
        );
        assert_eq!(style.primary.alpha, 16, "AlphaLevel");
        assert_eq!(
            style.back,
            AssColor::parse("&H8000FF00"),
            "half transparent"
        );
        assert_eq!(style.alignment, 3, "SSA 8 is read as bottom right");
    }

    #[test]
    fn missing_play_resolutions_follow_libass() {
        let script = AssScript::parse("[Script Info]\nPlayResY: 720\n");
        assert_eq!((script.play_res_x, script.play_res_y), (960.0, 720.0));
        let script = AssScript::parse("");
        assert_eq!((script.play_res_x, script.play_res_y), (384.0, 288.0));
        assert!(script.scaled_border_and_shadow);
    }

    #[test]
    fn ssa_alignments_become_numpad() {
        assert_eq!(
            [1, 2, 3, 5, 6, 7, 9, 10, 11].map(legacy_alignment),
            [1, 2, 3, 7, 8, 9, 4, 5, 6]
        );
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("1:02:03.45"), Some(3723.45));
        assert_eq!(parse_time("0:00:00.5"), Some(0.5));
        assert_eq!(parse_time("x"), None);
    }
}
