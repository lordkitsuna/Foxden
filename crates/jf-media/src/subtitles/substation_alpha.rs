//! The ASS (`AdvancedSubStationAlpha`) and SSA (`SubStationAlpha`)
//! loaders of libse 4.0.12. Every non-empty line of the events section
//! other than its format line is read as an event (comments and
//! `Comment:` lines too); a line whose times do not parse is an error.

use jf_core::dotnet_text;

use crate::subtitles::ass_formatting;
use crate::subtitles::libse_subtitle::LibseSubtitle;
use crate::subtitles::libse_subtitle::Paragraph;
use crate::subtitles::time_code::TimeCode;

/// libse stops collecting error text at this many UTF-16 units; with no
/// paragraph yet a further error ends the file.
const ERROR_TEXT_LIMIT: usize = 2000;

/// Where each field sits in a `Dialogue:` line; -1 for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    layer: i64,
    start: i64,
    end: i64,
    style: i64,
    actor: i64,
    name: i64,
    margin_l: i64,
    margin_r: i64,
    margin_v: i64,
    effect: i64,
    text: i64,
}

impl Columns {
    /// The default order (`Layer, Start, End, Style, Name, MarginL,
    /// MarginR, MarginV, Effect, Text`).
    const DEFAULT: Self = Self {
        layer: 0,
        start: 1,
        end: 2,
        style: 3,
        actor: -1,
        name: 4,
        margin_l: 5,
        margin_r: 6,
        margin_v: 7,
        effect: 8,
        text: 9,
    };

    const NONE: Self = Self {
        layer: -1,
        start: -1,
        end: -1,
        style: -1,
        actor: -1,
        name: -1,
        margin_l: -1,
        margin_r: -1,
        margin_v: -1,
        effect: -1,
        text: -1,
    };

    /// Sets the columns a format line names (`s` lower case, trimmed).
    fn read_format(&mut self, s: &str) {
        let fields: String = s.chars().skip(8).collect();
        for (position, field) in fields.split(',').enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            let slot = match field.trim() {
                "start" => &mut self.start,
                "end" => &mut self.end,
                "text" => &mut self.text,
                "style" => &mut self.style,
                "actor" => &mut self.actor,
                "name" => &mut self.name,
                "marginl" => &mut self.margin_l,
                "marginr" => &mut self.margin_r,
                "marginv" => &mut self.margin_v,
                "effect" => &mut self.effect,
                "layer" => &mut self.layer,
                _ => continue,
            };
            *slot = position;
        }
    }
}

/// Which loader runs: their section handling and field rules differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Advanced,
    Classic,
}

/// The section a line is in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Sections {
    events: bool,
    fonts: bool,
    graphics: bool,
}

impl Sections {
    fn set(&mut self, events: bool, fonts: bool, graphics: bool) {
        *self = Self {
            events,
            fonts,
            graphics,
        };
    }
}

/// The loader's running state.
#[derive(Debug)]
struct Loader {
    flavor: Flavor,
    columns: Columns,
    sections: Sections,
    error_count: usize,
    error_text_len: usize,
}

/// `AdvancedSubStationAlpha.LoadSubtitle`; returns the error count.
pub fn load_advanced(subtitle: &mut LibseSubtitle, lines: &[String]) -> usize {
    load(subtitle, lines, Flavor::Advanced)
}

/// `SubStationAlpha.LoadSubtitle`; returns the error count.
pub fn load_classic(subtitle: &mut LibseSubtitle, lines: &[String]) -> usize {
    load(subtitle, lines, Flavor::Classic)
}

fn load(subtitle: &mut LibseSubtitle, lines: &[String], flavor: Flavor) -> usize {
    subtitle.paragraphs.clear();
    let mut loader = Loader {
        flavor,
        columns: Columns::DEFAULT,
        sections: Sections::default(),
        error_count: 0,
        error_text_len: 0,
    };
    for (index, line) in lines.iter().enumerate() {
        let stop = match flavor {
            Flavor::Advanced => loader.advanced_line(subtitle, line, index + 1),
            Flavor::Classic => loader.classic_line(subtitle, line, index + 1),
        };
        if stop {
            break;
        }
    }
    subtitle.renumber();
    loader.error_count
}

impl Loader {
    /// One line of an ASS file; `true` ends the file.
    fn advanced_line(&mut self, subtitle: &mut LibseSubtitle, line: &str, number: usize) -> bool {
        let trimmed_start = line.trim_start().to_ascii_lowercase();
        let is_skipped = dotnet_text::is_blank(line) || trimmed_start.starts_with(';');
        if !is_skipped
            && (trimmed_start.starts_with("dialog:") || trimmed_start.starts_with("dialogue:"))
        {
            self.sections.set(true, false, false);
        }
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("[events]") {
            self.sections.set(true, false, false);
        } else if trimmed.eq_ignore_ascii_case("[fonts]") {
            self.sections.set(false, true, false);
        } else if trimmed.eq_ignore_ascii_case("[graphics]")
            || trimmed.eq_ignore_ascii_case("[Aegisub Extradata]")
        {
            self.sections.set(false, false, true);
        } else if !self.sections.fonts && !self.sections.graphics && self.sections.events {
            return self.event_line(subtitle, line, number);
        }
        false
    }

    /// One line of an SSA file; `true` ends the file.
    fn classic_line(&mut self, subtitle: &mut LibseSubtitle, line: &str, number: usize) -> bool {
        let trimmed = line.trim();
        if !line.is_empty() && line.trim_start().starts_with(';') {
            return false;
        }
        if trimmed.eq_ignore_ascii_case("[events]") {
            self.sections.set(true, false, false);
        } else if trimmed.eq_ignore_ascii_case("[fonts]") {
            self.sections.set(false, true, false);
        } else if trimmed.eq_ignore_ascii_case("[graphics]") {
            self.sections.set(false, false, true);
        } else if self.sections.events && !dotnet_text::is_blank(line) {
            return self.event_line(subtitle, line, number);
        }
        false
    }

    /// A format line or an event of the events section.
    fn event_line(&mut self, subtitle: &mut LibseSubtitle, line: &str, number: usize) -> bool {
        let s = line.trim().to_lowercase();
        if line.chars().count() > 10 && s.starts_with("format:") {
            if self.flavor == Flavor::Advanced {
                self.columns = Columns::NONE;
            }
            self.columns.read_format(&s);
            return false;
        }
        if s.is_empty() {
            return false;
        }
        let fields = self.fields(line, &s);
        match self.paragraph(&fields) {
            Some(paragraph) => {
                subtitle.paragraphs.push(paragraph);
                false
            }
            None => {
                self.error_count += 1;
                if self.error_text_len < ERROR_TEXT_LIMIT {
                    let message = format!("Line {number} - error reading time code: {line}\n");
                    self.error_text_len += message.encode_utf16().count();
                    false
                } else {
                    subtitle.paragraphs.is_empty()
                }
            }
        }
    }

    /// The comma-separated fields after a `Dialog:` or `Dialogue:` prefix
    /// (removed by length from the untrimmed line, as libse does).
    fn fields(&self, line: &str, s: &str) -> Vec<String> {
        let prefix = if s.starts_with("dialog:") {
            7
        } else if s.starts_with("dialogue:") {
            9
        } else {
            0
        };
        let mut rest: String = line.chars().skip(prefix).collect();
        if prefix > 0 && self.flavor == Flavor::Classic && rest.starts_with(' ') {
            rest.remove(0);
        }
        rest.split(',').map(str::to_owned).collect()
    }

    /// The paragraph of an event's fields, `None` when a time does not
    /// parse.
    fn paragraph(&self, fields: &[String]) -> Option<Paragraph> {
        let EventFields { start, end, text } = self.event_fields(fields);
        let text = match self.flavor {
            Flavor::Advanced => normalize_new_lines(&text),
            Flavor::Classic => ass_formatting::formatted_text(&text)?,
        };
        Some(Paragraph {
            number: 0,
            text,
            start: time_code(&start)?,
            end: time_code(&end)?,
        })
    }

    /// Start, end and text by the columns, in each loader's precedence
    /// (an index two fields share goes to the first in that order).
    fn event_fields(&self, fields: &[String]) -> EventFields {
        let columns = &self.columns;
        let mut event = EventFields::default();
        for (position, field) in fields.iter().enumerate() {
            let i = i64::try_from(position).unwrap_or(i64::MAX);
            let before_text: &[i64] = match self.flavor {
                Flavor::Advanced => &[
                    columns.style,
                    if columns.name == -1 {
                        columns.actor
                    } else {
                        -1
                    },
                    columns.name,
                    columns.margin_l,
                    columns.margin_r,
                    columns.margin_v,
                    columns.effect,
                    columns.layer,
                ],
                Flavor::Classic => &[columns.layer, columns.effect],
            };
            if i == columns.start {
                event.start = field.trim().to_owned();
            } else if i == columns.end {
                event.end = field.trim().to_owned();
            } else if before_text.contains(&i) {
            } else if i == columns.text {
                event.text.clone_from(field);
            } else if self.flavor == Flavor::Classic
                && [
                    columns.style,
                    columns.margin_l,
                    columns.margin_r,
                    columns.margin_v,
                    4,
                ]
                .contains(&i)
            {
            } else if i > columns.text {
                event.text = format!("{},{field}", event.text);
            }
        }
        event
    }
}

/// An event's start, end and text fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EventFields {
    start: String,
    end: String,
    text: String,
}

/// `GetTimeCodeFromString`: `h:mm:ss.cc`, `None` where `int.Parse` or
/// the part count would throw.
fn time_code(time: &str) -> Option<TimeCode> {
    let parts: Vec<&str> = time.split([':', '.']).collect();
    let [hours, minutes, seconds, hundredths, ..] = parts.as_slice() else {
        return None;
    };
    Some(TimeCode::from_parts(
        dotnet_text::parse_int(hours)?,
        dotnet_text::parse_int(minutes)?,
        dotnet_text::parse_int(seconds)?,
        dotnet_text::parse_int(hundredths)?.wrapping_mul(10),
    ))
}

/// `NormalizeNewLines`: `\N` and `\n` become line breaks.
#[must_use]
pub fn normalize_new_lines(text: &str) -> String {
    text.replace("\\N", "\n").replace("\\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::load_advanced;
    use super::load_classic;
    use crate::subtitles::libse_subtitle::LibseSubtitle;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn comments_and_bad_lines() {
        let mut subtitle = LibseSubtitle::default();
        let errors = load_advanced(
            &mut subtitle,
            &lines(
                "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                 Comment: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,a note\n\
                 ; a comment line\n\
                 Dialogue: 0,0:00:03.00,0:00:04.50,Default,,0,0,0,,one, two\\Nthree\n",
            ),
        );
        assert_eq!(errors, 1, "the ; line: {subtitle:?}");
        let texts: Vec<&str> = subtitle
            .paragraphs
            .iter()
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(
            texts,
            ["a note", "one, two\nthree"],
            "Comment lines are events"
        );
        assert_eq!(subtitle.paragraphs[1].number, 2);
        assert_eq!(subtitle.paragraphs[1].end.to_ticks(), 45_000_000);
    }

    #[test]
    fn classic_formats_text() {
        let mut subtitle = LibseSubtitle::default();
        let errors = load_classic(
            &mut subtitle,
            &lines(
                "[Events]\nFormat: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                 Dialogue: Marked=0,0:00:01.18,0:00:06.85,Default,,0,0,0,,{\\i1}tilted{\\i0} line\n",
            ),
        );
        assert_eq!(errors, 0, "{subtitle:?}");
        assert_eq!(subtitle.paragraphs[0].text, "<i>tilted</i> line");
    }
}
