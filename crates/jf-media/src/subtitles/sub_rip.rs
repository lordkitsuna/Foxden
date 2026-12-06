//! `SubRip`: the `.srt` loader of libse 4.0.12, as `SubtitleEditParser`
//! runs it (the file name is the extension, so never WSRT).

use jf_core::dotnet_text;

use crate::subtitles::libse_subtitle::LibseSubtitle;
use crate::subtitles::libse_subtitle::Paragraph;
use crate::subtitles::time_code::TimeCode;

/// What the next line should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expecting {
    Number,
    TimeCodes,
    Text,
}

/// The loader's state over one file.
#[derive(Debug)]
pub struct SubRip {
    paragraphs: Vec<Paragraph>,
    paragraph: Paragraph,
    last_number: Option<i32>,
    expecting: Expecting,
    is_ms_frames: bool,
    /// `ErrorCount`.
    pub error_count: usize,
}

/// The neighbours of a line.
#[derive(Debug, Clone, Copy)]
struct Ahead<'lines> {
    next: &'lines str,
    next_next: &'lines str,
    next_next_next: &'lines str,
}

impl SubRip {
    /// `LoadSubtitle` into `subtitle` (cleared first); returns the error
    /// count.
    pub fn load_into(subtitle: &mut LibseSubtitle, lines: &[String]) -> usize {
        let loader = Self::load(lines);
        let errors = loader.error_count;
        subtitle.paragraphs = loader.into_paragraphs();
        errors
    }

    /// `LoadSubtitle`: the paragraphs of `lines`.
    #[must_use]
    pub fn load(lines: &[String]) -> Self {
        let mut loader = Self {
            paragraphs: Vec::new(),
            paragraph: Paragraph::default(),
            last_number: None,
            expecting: Expecting::Number,
            is_ms_frames: true,
            error_count: 0,
        };
        let mut renumber = false;
        let line_at = |index: usize| lines.get(index).map_or("", String::as_str);
        for index in 0..lines.len() {
            let line = lines[index].trim_end().trim_matches('\u{7F}').to_owned();
            let ahead = Ahead {
                next: line_at(index + 1),
                next_next: line_at(index + 2),
                next_next_next: line_at(index + 3),
            };
            renumber |= loader.start_of_line(&line, index + 1 < lines.len());
            loader.read_line(&line, ahead);
        }
        loader.finish(renumber);
        loader
    }

    /// The paragraph breaks decided before reading `line`; whether
    /// paragraphs need renumbering.
    fn start_of_line(&mut self, line: &str, has_next: bool) -> bool {
        // Evaluated lazily as in libse: reading a time code line has a
        // side effect (the frames guess).
        if self.expecting == Expecting::Text
            && has_next
            && !self.paragraph.text.is_empty()
            && dotnet_text::parse_int(line).is_some()
            && self.read_time_codes(line.trim(), None)
        {
            self.push_paragraph();
            self.expecting = Expecting::Number;
        }
        if self.expecting == Expecting::Number && self.read_time_codes(line.trim(), None) {
            self.expecting = Expecting::TimeCodes;
            return true;
        }
        if !self.paragraph.text.is_empty()
            && self.expecting == Expecting::Text
            && self.read_time_codes(line.trim(), None)
        {
            self.push_paragraph();
            self.expecting = Expecting::TimeCodes;
            return true;
        }
        false
    }

    /// Ends the current paragraph and starts a new one.
    fn push_paragraph(&mut self) {
        let done = std::mem::take(&mut self.paragraph);
        self.last_number = Some(done.number);
        self.paragraphs.push(done);
    }

    fn finish(&mut self, renumber: bool) {
        if !self.paragraph.is_default() || self.expecting == Expecting::Text {
            let last = std::mem::take(&mut self.paragraph);
            self.paragraphs.push(last);
        }
        if renumber {
            let mut numbered = LibseSubtitle {
                paragraphs: std::mem::take(&mut self.paragraphs),
                header: None,
            };
            numbered.renumber();
            self.paragraphs = numbered.paragraphs;
        }
        for paragraph in &mut self.paragraphs {
            if self.is_ms_frames {
                let start = frames_to_milliseconds(paragraph.start.milliseconds());
                paragraph.start.set_milliseconds(start);
                let end = frames_to_milliseconds(paragraph.end.milliseconds());
                paragraph.end.set_milliseconds(end);
            }
            let trimmed = paragraph.text.trim_end().len();
            paragraph.text.truncate(trimmed);
        }
    }

    /// The paragraphs read.
    #[must_use]
    pub fn into_paragraphs(self) -> Vec<Paragraph> {
        self.paragraphs
    }

    fn read_line(&mut self, line: &str, ahead: Ahead<'_>) {
        match self.expecting {
            Expecting::Number => self.read_number(line, ahead),
            Expecting::TimeCodes => {
                let mut paragraph = std::mem::take(&mut self.paragraph);
                if self.read_time_codes(line, Some(&mut paragraph)) {
                    paragraph.text = String::new();
                    self.expecting = Expecting::Text;
                } else if !dotnet_text::is_blank(line) {
                    self.error_count += 1;
                    self.expecting = Expecting::Number;
                }
                self.paragraph = paragraph;
            }
            Expecting::Text => self.read_text(line, ahead),
        }
    }

    fn read_number(&mut self, line: &str, ahead: Ahead<'_>) {
        if let Some(number) = dotnet_text::parse_int(line) {
            self.paragraph.number = number;
            self.expecting = Expecting::TimeCodes;
        } else if !dotnet_text::is_blank(line) {
            let follows = self
                .last_number
                .is_some_and(|last| (last + 1).to_string() == ahead.next_next);
            match self.paragraphs.last_mut().filter(|_| follows) {
                Some(last) => {
                    last.text = format!("{}\n{}", last.text, line.trim()).trim().to_owned();
                }
                None => self.error_count += 1,
            }
        }
    }

    fn read_text(&mut self, line: &str, ahead: Ahead<'_>) {
        let integer = dotnet_text::parse_int(line);
        if integer.is_some()
            && (self.read_time_codes(ahead.next, None)
                || (ahead.next.is_empty() && self.read_time_codes(ahead.next_next, None)))
        {
            self.push_paragraph();
            self.expecting = Expecting::Number;
            if let Some(number) = integer {
                self.paragraph.number = number;
            }
        } else if self.read_time_codes(line, None) {
            if self.paragraph.end.total_milliseconds > 0.0 || !self.paragraph.text.is_empty() {
                self.push_paragraph();
            }
            self.paragraph = Paragraph::default();
            let mut paragraph = std::mem::take(&mut self.paragraph);
            self.read_time_codes(line, Some(&mut paragraph));
            self.paragraph = paragraph;
            self.expecting = Expecting::Text;
        } else if !dotnet_text::is_blank(line)
            || self.is_text(ahead.next)
            || self.is_text(ahead.next_next)
            || ahead.next_next_next == next_number(&self.paragraph)
        {
            if !self.paragraph.text.is_empty() {
                self.paragraph.text.push('\n');
            }
            self.paragraph
                .text
                .push_str(line.replace('\0', " ").trim_end());
        } else if line.is_empty() && self.paragraph.text.is_empty() {
            if !ahead.next.is_empty()
                && (dotnet_text::parse_int(ahead.next).is_some()
                    || self.read_time_codes(ahead.next, None))
            {
                self.push_paragraph();
                self.expecting = Expecting::Number;
            }
        } else if line.is_empty() && ahead.next.is_empty() {
            self.paragraph.text.push('\n');
        } else {
            self.push_paragraph();
            self.expecting = Expecting::Number;
        }
    }

    /// `IsText`.
    fn is_text(&mut self, text: &str) -> bool {
        !(dotnet_text::is_blank(text)
            || dotnet_text::parse_int(text).is_some()
            || self.read_time_codes(text.trim(), None))
    }

    /// `TryReadTimeCodesLine`: whether `input` is a time code line; sets
    /// `paragraph`'s times when given. Every time code line read clears
    /// the "milliseconds are frames" guess unless it has two-digit
    /// values up to 30.
    fn read_time_codes(&mut self, input: &str, paragraph: Option<&mut Paragraph>) -> bool {
        let Some(parts) = time_code_parts(input) else {
            return false;
        };
        let Some(values) = parse_parts(&parts) else {
            return false;
        };
        if self.is_ms_frames
            && (parts[3].chars().count() != 2
                || values[3] > 30
                || parts[7].chars().count() != 2
                || values[7] > 30)
        {
            self.is_ms_frames = false;
        }
        if let Some(paragraph) = paragraph {
            paragraph.start = TimeCode::from_parts(values[0], values[1], values[2], values[3]);
            if parts[0].starts_with('-') && paragraph.start.total_milliseconds > 0.0 {
                paragraph.start.total_milliseconds = -paragraph.start.total_milliseconds;
            }
            paragraph.end = TimeCode::from_parts(values[4], values[5], values[6], values[7]);
            if parts[4].starts_with('-') && paragraph.end.total_milliseconds > 0.0 {
                paragraph.end.total_milliseconds = -paragraph.end.total_milliseconds;
            }
        }
        true
    }
}

/// `GetLastNumber`: the number after the paragraph's.
fn next_number(paragraph: &Paragraph) -> String {
    (paragraph.number + 1).to_string()
}

/// `FramesToMillisecondsMax999` at libse's default 23.976 fps.
fn frames_to_milliseconds(frames: i32) -> i32 {
    let per_frame = 1000.0 / (24_000.0 / 1001.0);
    let milliseconds = (f64::from(frames) * per_frame).round();
    #[expect(clippy::cast_possible_truncation, reason = "a frame count times 42")]
    let milliseconds = milliseconds as i32;
    milliseconds.min(999)
}

/// The eight number texts of a time code line after libse's repairs, or
/// `None` when it is not one.
fn time_code_parts(input: &str) -> Option<Vec<String>> {
    let stripped = input.trim_start_matches(['-', ' ']);
    if stripped.chars().count() < 10 || !stripped.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let line = repaired(input);
    if !is_valid_time_code(&line) {
        return None;
    }
    let joined: String = line
        .replace("-->", ":")
        .chars()
        .filter(|c| *c != ' ')
        .collect();
    let parts: Vec<String> = joined.split([':', ',']).map(str::to_owned).collect();
    (parts.len() >= 8).then_some(parts)
}

/// The eight parts as numbers (`int.Parse`; any failure fails the line).
fn parse_parts(parts: &[String]) -> Option<[i32; 8]> {
    let mut values = [0; 8];
    for (value, part) in values.iter_mut().zip(parts) {
        *value = dotnet_text::parse_int(part)?;
    }
    Some(values)
}

/// libse's fixes of badly written separators and positions.
fn repaired(input: &str) -> String {
    const SEPARATOR: &str = " --> ";
    let mut line: String = input
        .chars()
        .map(|c| match c {
            '\u{060C}' | '\u{F7C8}' | '\u{00A1}' => ',',
            '\u{200B}' | '\u{FEFF}' => ' ',
            other => other,
        })
        .collect();
    for bad in [
        " -> ",
        " —> ",
        " ——> ",
        " - > ",
        " ->> ",
        " -- > ",
        " - -> ",
        " -->> ",
        " ---> ",
    ] {
        line = line.replace(bad, SEPARATOR);
    }
    line = line
        .replace("  ", " ")
        .replace(": ", ":")
        .replace(" :", ":");
    let mut chars: Vec<char> = dotnet_trim(&line).chars().collect();
    // Position values after the time codes go.
    if chars.len() > 30 {
        for cut in [29, 28, 27] {
            if chars[cut] == ' ' {
                chars.truncate(cut);
                break;
            }
        }
    }
    let spaceless: String = chars.into_iter().filter(|c| *c != ' ').collect();
    let line = dotnet_trim(&spaceless.replace("-->", SEPARATOR)).replace('.', ":");
    fix_separators(&line)
}

/// `00:00:02:000 --> ...`: the millisecond separators become commas, and
/// a missing hour is added.
fn fix_separators(line: &str) -> String {
    let mut chars: Vec<char> = line.chars().collect();
    if chars.len() >= 29 && matches!(chars[8], ':' | ';') {
        chars[8] = ',';
    }
    if (29..=30).contains(&chars.len()) && matches!(chars[25], ':' | ';') {
        chars[25] = ',';
    }
    let short = chars.len() == 23
        && chars[2] == ':'
        && chars[5] == ','
        && chars[9] == ' '
        && chars[12] == '>'
        && chars[13] == ' '
        && chars[16] == ':'
        && chars[19] == ',';
    if short {
        chars.splice(14..14, "00:".chars());
        chars.splice(0..0, "00:".chars());
    }
    chars.into_iter().collect()
}

/// `string.Trim()`: white space at both ends.
fn dotnet_trim(text: &str) -> &str {
    text.trim_matches(char::is_whitespace)
}

/// `IsValidTimeCode`: `-?d+:-?d+:-?d+[:,]-?d+ --> ...` ignoring white
/// space, the end time's last part optional.
fn is_valid_time_code(line: &str) -> bool {
    let mut step = 0;
    for c in line.chars() {
        if c.is_whitespace() {
            continue;
        }
        let digit = c.is_ascii_digit();
        step = match step {
            0 | 2 | 4 | 9 | 11 if c == '-' || digit => step + 1,
            1 | 3 | 10 | 12 if digit => step,
            1 | 3 | 10 | 12 if c == ':' => step + 1,
            5 | 13 if digit => step,
            5 | 13 if c == ',' || c == ':' => step + 1,
            6 | 14 if digit => step,
            6 | 14 | 7 if c == '-' => step + 1,
            8 if c == '>' => step + 1,
            _ => return false,
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::SubRip;
    use super::is_valid_time_code;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn time_code_lines() {
        assert!(is_valid_time_code("00:02:17,440 --> 00:02:20,375"));
        assert!(
            !is_valid_time_code("00:02:17,440 -> 00:02:20,375"),
            "repairs come first"
        );
        let loader = SubRip::load(&lines("1\n04:48,460 --> 04:52,364\nshort hours\n"));
        let paragraphs = loader.into_paragraphs();
        assert_eq!(paragraphs.len(), 1, "{paragraphs:?}");
        assert_eq!(paragraphs[0].start.to_ticks(), 2_884_600_000);
    }

    #[test]
    fn frames_in_the_millisecond_place() {
        let paragraphs =
            SubRip::load(&lines("1\n00:00:01,12 --> 00:00:02,24\nframes\n")).into_paragraphs();
        assert_eq!(
            paragraphs[0].start.to_ticks(),
            15_000_000,
            "12 frames at 23.976 fps: 500.49999 ms"
        );
        assert_eq!(
            paragraphs[0].end.to_ticks(),
            29_990_000,
            "24 frames: at most 999 ms"
        );
    }
}
