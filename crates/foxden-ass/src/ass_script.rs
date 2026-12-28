//! `AssScript`: an ASS/SSA subtitle script read as libass reads it: the
//! `[Script Info]` values the renderer needs, the styles and the dialogue
//! events, each section's fields named by its `Format:` line (ADR 0036).

use crate::ass_color::AssColor;

/// libass's play resolution when a script names neither.
const DEFAULT_PLAY_RES_X: f64 = 384.0;
const DEFAULT_PLAY_RES_Y: f64 = 288.0;

/// The standard `Format:` lines (libass's `ass_style_format` and the
/// others), which a section without one is read by.
const ASS_STYLE_FORMAT: &str = "Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
     OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, \
     Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding";
const ASS_EVENT_FORMAT: &str =
    "Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text";
const SSA_STYLE_FORMAT: &str = "Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
     TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, \
     MarginL, MarginR, MarginV, AlphaLevel, Encoding";
const SSA_EVENT_FORMAT: &str =
    "Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text";

/// The `[Script Info]` keys libass notes as seen (its `SINFO_` flags),
/// for its test of ffmpeg's old converted subtitles.
const NOTED_INFO_KEYS: [&str; 11] = [
    "PlayResX",
    "PlayResY",
    "LayoutResX",
    "LayoutResY",
    "Timer",
    "WrapStyle",
    "ScaledBorderAndShadow",
    "Kerning",
    "YCbCr Matrix",
    "Language",
    "ScriptType",
];

/// A parsed script.
#[derive(Debug, Clone, PartialEq)]
pub struct AssScript {
    pub play_res_x: f64,
    pub play_res_y: f64,
    /// `LayoutResX`/`LayoutResY` (libass 0.17): the size the script was
    /// laid out over, which libass puts before the storage size; 0 when
    /// the script names none (libass needs both).
    pub layout_res_x: f64,
    pub layout_res_y: f64,
    /// `WrapStyle`: 0 smart (upper line wider), 1 end of line, 2 none, 3
    /// smart (lower line wider).
    pub wrap_style: u8,
    /// Whether outlines and shadows scale with the play resolution.
    /// libass's default is no; yes when the script says so, or (unless
    /// it says otherwise) has a `Format:` line other than the standard
    /// one, or looks like ffmpeg's converted subtitles of 2014-2020,
    /// which expected yes.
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

/// libass's track type: from the styles section's name, or a
/// `ScriptType` of `v4.00` (SSA) or `v4.00+` (ASS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackType {
    Unknown,
    Ass,
    Ssa,
}

impl TrackType {
    /// The standard style and event formats: SSA's for an SSA track,
    /// else ASS's (libass's fallback when a section has no format).
    fn fallback_formats(self) -> (&'static str, &'static str) {
        if self == Self::Ssa {
            (SSA_STYLE_FORMAT, SSA_EVENT_FORMAT)
        } else {
            (ASS_STYLE_FORMAT, ASS_EVENT_FORMAT)
        }
    }

    /// The formats a `Format:` line is compared with: ASS's for an ASS
    /// track, else SSA's (libass's `custom_format_line_compatibility`).
    fn standard_formats(self) -> (&'static str, &'static str) {
        if self == Self::Ass {
            (ASS_STYLE_FORMAT, ASS_EVENT_FORMAT)
        } else {
            (SSA_STYLE_FORMAT, SSA_EVENT_FORMAT)
        }
    }

    /// A `ScriptType` value as libass's `parse_script_type` reads it:
    /// from its end, `4.00` with or without a `+`; `None` leaves the
    /// type as it was.
    fn from_script_type(value: &str) -> Option<Self> {
        let value = value.trim_end();
        if value.len() < 4 {
            return None;
        }
        let (kind, version) = match value.strip_suffix('+') {
            Some(version) => (Self::Ass, version),
            None => (Self::Ssa, value),
        };
        version.ends_with("4.00").then_some(kind)
    }
}

/// What libass notes about a script while reading it, beside the
/// values it keeps.
struct ReadingNotes {
    track_type: TrackType,
    /// `NOTED_INFO_KEYS` seen.
    info_keys: Vec<&'static str>,
    /// A `; Script generated by FFmpeg/Lavc` comment in `[Script Info]`.
    by_ffmpeg: bool,
    style_format: Option<Vec<String>>,
    event_format: Option<Vec<String>>,
}

impl ReadingNotes {
    fn saw_info_key(&mut self, key: &str) {
        if let Some(noted) = NOTED_INFO_KEYS.iter().find(|noted| **noted == key)
            && !self.info_keys.contains(noted)
        {
            self.info_keys.push(noted);
        }
    }

    /// libass's `detect_legacy_conv_subs`: ffmpeg's comment and exactly
    /// the `ScriptType` and `PlayRes` headers ffmpeg wrote, and one style
    /// named `Default...`.
    fn is_legacy_ffmpeg(&self, styles: &[AssStyle]) -> bool {
        let mut keys = self.info_keys.clone();
        keys.sort_unstable();
        self.by_ffmpeg
            && keys == ["PlayResX", "PlayResY", "ScriptType"]
            && styles.len() == 1
            && styles[0].name.starts_with("Default")
    }

    /// The style format, the standard one when the script has none yet.
    fn style_format(&mut self) -> &[String] {
        let fallback = self.track_type.fallback_formats().0;
        self.style_format
            .get_or_insert_with(|| format_fields(fallback))
    }

    /// The event format, the standard one when the script has none yet.
    fn event_format(&mut self) -> &[String] {
        let fallback = self.track_type.fallback_formats().1;
        self.event_format
            .get_or_insert_with(|| format_fields(fallback))
    }
}

/// The field names of a `Format:` value, in lower case: libass compares
/// them in any case (`ass_strcasecmp`).
fn format_fields(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|field| field.trim().to_ascii_lowercase())
        .collect()
}

/// libass's `format_line_compare`: the same names in the same order,
/// in any case and spacing, `Actor` read as `Name`, a trailing comma
/// ignored.
fn is_same_format(format: &str, standard: &str) -> bool {
    let tokens = |value: &str| -> Vec<String> {
        let mut tokens: Vec<String> = value
            .split(',')
            .map(|token| {
                let token = token.trim();
                if token == "Actor" { "Name" } else { token }.to_ascii_lowercase()
            })
            .collect();
        if tokens.last().is_some_and(String::is_empty) {
            tokens.pop();
        }
        tokens
    };
    tokens(format) == tokens(standard)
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
            layout_res_x: 0.0,
            layout_res_y: 0.0,
            wrap_style: 0,
            scaled_border_and_shadow: false,
            styles: Vec::new(),
            events: Vec::new(),
        };
        let mut section = Section::Other;
        let mut notes = ReadingNotes {
            track_type: TrackType::Unknown,
            info_keys: Vec::new(),
            by_ffmpeg: false,
            style_format: None,
            event_format: None,
        };
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.starts_with('[') {
                section = match line.to_ascii_lowercase().as_str() {
                    "[script info]" => Section::Info,
                    "[v4 styles]" => {
                        notes.track_type = TrackType::Ssa;
                        Section::Styles
                    }
                    "[v4+ styles]" => {
                        notes.track_type = TrackType::Ass;
                        Section::Styles
                    }
                    "[v4 styles+]" => Section::Styles,
                    "[events]" => Section::Events,
                    _ => Section::Other,
                };
                continue;
            }
            if section == Section::Info && line.starts_with("; Script generated by FFmpeg/Lavc") {
                notes.by_ffmpeg = true;
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim_start();
            script.read_line(&mut notes, section, key.trim(), value);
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

    fn read_line(&mut self, notes: &mut ReadingNotes, section: Section, key: &str, value: &str) {
        match (section, key) {
            (Section::Info, key) => {
                notes.saw_info_key(key);
                if key == "ScriptType"
                    && let Some(kind) = TrackType::from_script_type(value)
                {
                    notes.track_type = kind;
                }
                self.read_info(key, value);
            }
            (Section::Styles | Section::Events, "Format") => {
                let (style_standard, event_standard) = notes.track_type.standard_formats();
                let standard = if section == Section::Styles {
                    style_standard
                } else {
                    event_standard
                };
                // Scripts with their own format lines were written when
                // libass defaulted to yes (`custom_format_line_compatibility`).
                if !notes.info_keys.contains(&"ScaledBorderAndShadow")
                    && !is_same_format(value, standard)
                {
                    self.scaled_border_and_shadow = true;
                }
                if section == Section::Styles {
                    notes.style_format = Some(format_fields(value));
                } else {
                    notes.event_format = Some(format_fields(value));
                    if notes.is_legacy_ffmpeg(&self.styles) {
                        self.scaled_border_and_shadow = true;
                    }
                }
            }
            (Section::Styles, "Style") => {
                let is_ssa = notes.track_type == TrackType::Ssa;
                let style = read_style(notes.style_format(), value, is_ssa);
                self.styles.push(style);
            }
            (Section::Events, "Dialogue") => {
                let event = read_event(notes.event_format(), value);
                self.events.push(event);
            }
            _ => {}
        }
    }

    fn read_info(&mut self, key: &str, value: &str) {
        let number = || value.trim().parse::<f64>().ok();
        match key {
            "PlayResX" => self.play_res_x = number().unwrap_or(0.0),
            "PlayResY" => self.play_res_y = number().unwrap_or(0.0),
            "LayoutResX" => self.layout_res_x = number().unwrap_or(0.0),
            "LayoutResY" => self.layout_res_y = number().unwrap_or(0.0),
            "WrapStyle" => {
                self.wrap_style = value
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|style| *style <= 3)
                    .unwrap_or(0);
            }
            "ScaledBorderAndShadow" => {
                // libass's `parse_bool`: `yes` in any case as a prefix,
                // or a number above 0.
                let value = value.trim_start();
                let number: String = value
                    .char_indices()
                    .take_while(|(index, char)| {
                        char.is_ascii_digit() || (*index == 0 && matches!(char, '+' | '-'))
                    })
                    .map(|(_, char)| char)
                    .collect();
                self.scaled_border_and_shadow = value
                    .get(..3)
                    .is_some_and(|start| start.eq_ignore_ascii_case("yes"))
                    || number.parse::<i64>().is_ok_and(|number| number > 0);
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

/// `value`'s fields by `format`'s names (lower case); the last takes the
/// rest.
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
            "name" => {
                let name = field.trim().trim_start_matches('*');
                style.name = if name.is_empty() { "Default" } else { name }.to_owned();
            }
            "fontname" => style.font_name = field.trim().trim_start_matches('@').to_owned(),
            "fontsize" => style.font_size = number(field, style.font_size),
            "primarycolour" => style.primary = AssColor::parse(field),
            "secondarycolour" => style.secondary = AssColor::parse(field),
            // SSA's `TertiaryColour` is not read: libass outlines SSA
            // text in its `BackColour`.
            "outlinecolour" => style.outline = AssColor::parse(field),
            "backcolour" => {
                style.back = AssColor::parse(field);
                if is_ssa {
                    style.outline = style.back;
                }
            }
            "alphalevel" => alpha_level = field.trim().parse::<i64>().unwrap_or(0),
            "bold" => style.weight = weight(field),
            "italic" => style.italic = flag(field),
            "underline" => style.underline = flag(field),
            "strikeout" => style.strike_out = flag(field),
            "scalex" => style.scale_x = number(field, 100.0).max(0.0),
            "scaley" => style.scale_y = number(field, 100.0).max(0.0),
            // libass holds a style's spacing at 0 or more (`\fsp` may
            // still be negative).
            "spacing" => style.spacing = number(field, 0.0).max(0.0),
            "angle" => style.angle = number(field, 0.0),
            "borderstyle" => style.border_style = if number(field, 1.0) >= 3.0 { 3 } else { 1 },
            "outline" => style.outline_width = number(field, 2.0).max(0.0),
            "shadow" => style.shadow = number(field, 2.0).max(0.0),
            "alignment" => {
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
            "marginl" => style.margin_left = number(field, 0.0),
            "marginr" => style.margin_right = number(field, 0.0),
            "marginv" => style.margin_vertical = number(field, 0.0),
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

/// A `Dialogue:` line; fields the format leaves out, and times that do
/// not read, are 0 (an event ending at 0 never shows), as in libass.
fn read_event(format: &[String], value: &str) -> AssEvent {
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
    let number = |text: &str| text.trim().parse::<f64>().unwrap_or(0.0);
    for (name, field) in fields(format, value) {
        match name {
            "layer" => event.layer = field.trim().parse().unwrap_or(0),
            "start" => event.start = parse_time(field),
            "end" => event.end = parse_time(field),
            "style" => event.style = field.trim().to_owned(),
            "marginl" => event.margin_left = number(field),
            "marginr" => event.margin_right = number(field),
            "marginv" => event.margin_vertical = number(field),
            "text" => event.text = field.to_owned(),
            _ => {}
        }
    }
    event
}

/// An event time in seconds, as libass's `string2timecode` reads it:
/// `sscanf`'s `%d:%d:%d.%d`, the last number counted in centiseconds
/// whatever its digits (`0:00:01.5` is 1.05 s, `0:00:01.500` 6 s), the
/// rest of the field ignored; 0 when the four numbers do not read.
pub fn parse_time(text: &str) -> f64 {
    let mut rest = text;
    let mut numbers = [0.0; 4];
    for (index, number) in numbers.iter_mut().enumerate() {
        if index > 0 {
            let separator = if index == 3 { '.' } else { ':' };
            let Some(after) = rest.strip_prefix(separator) else {
                return 0.0;
            };
            rest = after;
        }
        let Some((value, after)) = scan_integer(rest) else {
            return 0.0;
        };
        *number = f64::from(value);
        rest = after;
    }
    let [hours, minutes, seconds, centiseconds] = numbers;
    // libass's milliseconds (whole numbers, exact in an f64), then
    // seconds.
    let milliseconds = ((hours * 60.0 + minutes) * 60.0 + seconds) * 1000.0 + centiseconds * 10.0;
    milliseconds / 1000.0
}

/// `sscanf`'s `%d` at the start of `text`: white space skipped, a sign,
/// at least one digit; the number and what follows it.
fn scan_integer(text: &str) -> Option<(i32, &str)> {
    let text = text.trim_start_matches(|character: char| matches!(character, ' ' | '\t'..='\r'));
    let sign = usize::from(text.starts_with(['+', '-']));
    let digits = text[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (number, rest) = text.split_at(sign + digits);
    let value = number.parse::<i32>().ok()?;
    Some((value, rest))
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
Dialogue: 0,0:00:01.5,0:00:01.500,Default,,0,0,0,,libass's fractions\r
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
        assert_eq!(script.events.len(), 3, "comments are skipped");
        let event = &script.events[0];
        assert_eq!((event.layer, event.start, event.end), (1, 0.5, 62.25));
        assert_eq!(event.text, "HARBOUR, MARKET", "the text keeps its commas");
        assert_eq!(event.margin_vertical, 15.0);
        let untimed = &script.events[1];
        assert_eq!(
            (untimed.start, untimed.end, untimed.text.as_str()),
            (0.0, 2.0, "untimed"),
            "a start that does not read is 0, as in libass"
        );
        let fractions = &script.events[2];
        assert_eq!(
            (fractions.start, fractions.end),
            (1.05, 6.0),
            "fractions are centiseconds whatever their digits"
        );
    }

    #[test]
    fn format_names_match_in_any_case() {
        let script = AssScript::parse(
            "[Script Info]\nLayoutResX: 1920\nLayoutResY: 1080\n\n\
             [V4+ Styles]\nFormat: NAME, FontName, FONTSIZE, bold\n\
             Style: Sign,Gelasio,40,1\n\n\
             [Events]\nFormat: Layer, START, end, style, TEXT\n\
             Dialogue: 2,0:00:01.00,0:00:02.00,Sign,a, b\n",
        );
        let sign = script.style("Sign");
        assert_eq!(
            (sign.font_name.as_str(), sign.font_size, sign.weight),
            ("Gelasio", 40.0, 700)
        );
        let event = &script.events[0];
        assert_eq!(
            (
                event.layer,
                event.start,
                event.end,
                event.style.as_str(),
                event.text.as_str()
            ),
            (2, 1.0, 2.0, "Sign", "a, b")
        );
        assert_eq!((script.layout_res_x, script.layout_res_y), (1920.0, 1080.0));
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
        assert!(!script.scaled_border_and_shadow, "libass's default is no");
    }

    const STYLES: &str = "[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, \
        SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, \
        ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, \
        MarginV, Encoding\nStyle: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,\
        0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n";
    const EVENTS: &str = "[Events]\nFormat: Layer, Start, End, Style, Actor, MarginL, MarginR, \
        MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Hi\n";

    #[test]
    fn scaled_borders_follow_libass() {
        let standard = format!("[Script Info]\nScriptType: v4.00+\n{STYLES}{EVENTS}");
        let script = AssScript::parse(&standard);
        assert!(!script.scaled_border_and_shadow, "standard formats: no");
        assert_eq!(script.events.len(), 1, "Actor reads as Name");

        let custom = format!("[Script Info]\n{STYLES}[Events]\nFormat: Layer, Start, End, Text\n");
        assert!(
            AssScript::parse(&custom).scaled_border_and_shadow,
            "custom format: yes"
        );
        let said_no = format!(
            "[Script Info]\nScaledBorderAndShadow: no\n{STYLES}[Events]\n\
            Format: Layer, Start, End, Text\n"
        );
        assert!(
            !AssScript::parse(&said_no).scaled_border_and_shadow,
            "the script's word wins"
        );
        for (value, scaled) in [
            ("yes", true),
            ("YES please", true),
            ("2", true),
            ("0", false),
            ("no", false),
        ] {
            let text = format!("[Script Info]\nScaledBorderAndShadow: {value}\n");
            assert_eq!(
                AssScript::parse(&text).scaled_border_and_shadow,
                scaled,
                "{value}"
            );
        }

        let ffmpeg = format!(
            "[Script Info]\n; Script generated by FFmpeg/Lavc58.54.100\nScriptType: v4.00+\n\
             PlayResX: 384\nPlayResY: 288\n\n{STYLES}{EVENTS}"
        );
        assert!(
            AssScript::parse(&ffmpeg).scaled_border_and_shadow,
            "ffmpeg 2014-2020: yes"
        );
        let edited = ffmpeg.replace("PlayResY: 288\n", "PlayResY: 288\nWrapStyle: 0\n");
        assert!(
            !AssScript::parse(&edited).scaled_border_and_shadow,
            "an edited one: no"
        );
    }

    #[test]
    fn sections_without_formats_read_the_standard_ones() {
        let text = "[Script Info]\n[V4+ Styles]\nStyle: Big,Arial,40,&H00FFFFFF,&H000000FF,\
            &H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,8,10,10,10,1\n[Events]\n\
            Dialogue: 1,0:00:01.00,0:00:02.50,Big,,0,0,0,,Hello\n";
        let script = AssScript::parse(text);
        assert_eq!(script.styles[0].name, "Big");
        assert!(
            (script.styles[0].font_size - 40.0).abs() < f64::EPSILON,
            "font size"
        );
        assert_eq!(script.styles[0].alignment, 8, "alignment");
        assert_eq!(script.events.len(), 1, "the event is read");
        assert_eq!(script.events[0].layer, 1);
        assert!((script.events[0].end - 2.5).abs() < 1e-9, "end");
        assert_eq!(script.events[0].text, "Hello");
        assert!(
            !script.scaled_border_and_shadow,
            "no format line is no custom one"
        );
    }

    #[test]
    fn script_types_follow_libass() {
        assert_eq!(TrackType::from_script_type(" v4.00+"), Some(TrackType::Ass));
        assert_eq!(TrackType::from_script_type("V4.00"), Some(TrackType::Ssa));
        assert_eq!(TrackType::from_script_type("4.00+ "), Some(TrackType::Ass));
        assert_eq!(TrackType::from_script_type("v4"), None);
        assert_eq!(TrackType::from_script_type("v5.00"), None);
    }

    #[test]
    fn ssa_alignments_become_numpad() {
        assert_eq!(
            [1, 2, 3, 5, 6, 7, 9, 10, 11].map(legacy_alignment),
            [1, 2, 3, 7, 8, 9, 4, 5, 6]
        );
    }

    #[test]
    fn times_read_as_libass_reads_them() {
        assert_eq!(parse_time("1:02:03.45"), 3723.45);
        assert_eq!(parse_time("0:00:00.5"), 0.05, "5 centiseconds");
        assert_eq!(parse_time("0:00:01.500"), 6.0, "500 centiseconds");
        assert_eq!(
            parse_time(" 0: 01:02.03 trailing"),
            62.03,
            "sscanf's blanks"
        );
        assert_eq!(parse_time("0:00:01.-50"), 0.5, "signed, as %d reads");
        assert_eq!(parse_time("0:00:05"), 0.0, "no fraction: unread");
        assert_eq!(parse_time("1.5:00:00.00"), 0.0);
        assert_eq!(parse_time("x"), 0.0);
    }
}
