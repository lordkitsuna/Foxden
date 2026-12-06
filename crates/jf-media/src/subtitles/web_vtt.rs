//! The `WebVTT` loader of libse 4.0.12 (with its default settings:
//! `X-TIMESTAMP-MAP` honoured at a 90 kHz timescale, no merging of equal
//! lines). Cue settings `position:`/`line:` become an ASS `{\anN}` tag in
//! front of the text; `&gt;`, `&lt;` and `&amp;` are decoded.

use std::sync::LazyLock;

use jf_core::dotnet_text;
use regex::Regex;

use crate::subtitles::libse_subtitle::LibseSubtitle;
use crate::subtitles::libse_subtitle::Paragraph;
use crate::subtitles::time_code::TimeCode;

/// `WebVttTimescale`.
const TIMESCALE: f64 = 90_000.0;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern compiles")
}

/// `RegexTimeCodes`: `h:m:s.f --> h:m:s.f`.
pub static TIME_CODES: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^-?\d+:-?\d+:-?\d+\.-?\d+\s*-->\s*-?\d+:-?\d+:-?\d+\.-?\d+"));
/// `RegexTimeCodesMiddle`: the start without hours.
pub static TIME_CODES_MIDDLE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^-?\d+:-?\d+\.-?\d+\s*-->\s*-?\d+:-?\d+:-?\d+\.-?\d+"));
/// `RegexTimeCodesShort`: neither with hours.
pub static TIME_CODES_SHORT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^-?\d+:-?\d+\.-?\d+\s*-->\s*-?\d+:-?\d+\.-?\d+"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\d+$"));
static EPISODE_NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^\d+x\d+$"));

/// An exception libse lets escape `LoadSubtitle` (a `LOCAL:` time that
/// `int.Parse` refuses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The loader's running state.
#[derive(Debug, Default)]
struct Loader {
    paragraph: Option<Paragraph>,
    position_info: String,
    had_empty_line: bool,
    numbers: usize,
    add_seconds: f64,
    /// Inside a `NOTE`, `STYLE` or `REGION` block (libse keeps three
    /// flags, which are only ever on together while all are skipped).
    in_block: bool,
    error_count: usize,
}

/// `WebVTT.LoadSubtitle` into `subtitle` (not cleared); the error count.
///
/// # Errors
/// An `X-TIMESTAMP-MAP` whose `LOCAL` time does not parse.
pub fn load(subtitle: &mut LibseSubtitle, lines: &[String]) -> Result<usize, Unreadable> {
    let mut loader = Loader::default();
    for index in 0..lines.len() {
        loader.line(subtitle, lines, index)?;
    }
    if let Some(mut last) = loader.paragraph.take() {
        let trimmed = last.text.trim_end().len();
        last.text.truncate(trimmed);
        subtitle.paragraphs.push(last);
    }
    let count = subtitle.paragraphs.len();
    if count > 3
        && loader.numbers + 1 >= count
        && lines.first().is_some_and(|first| first == "WEBVTT FILE")
    {
        // Left to the numbered loader.
        return Ok(count + 1);
    }
    for paragraph in &mut subtitle.paragraphs {
        let decoded = paragraph
            .text
            .replace("&gt;", ">")
            .replace("&lt;", "<")
            .replace("&amp;", "&");
        paragraph.text = remove_weird_repeating_header(&decoded);
    }
    subtitle.renumber();
    subtitle.header = Some("WEBVTT".to_owned());
    Ok(loader.error_count)
}

/// `IsMine`: a fresh load reads more paragraphs than errors.
#[must_use]
pub fn is_mine(lines: &[String]) -> bool {
    let mut subtitle = LibseSubtitle::default();
    load(&mut subtitle, lines).is_ok_and(|errors| subtitle.paragraphs.len() > errors)
}

impl Loader {
    fn line(
        &mut self,
        subtitle: &mut LibseSubtitle,
        lines: &[String],
        index: usize,
    ) -> Result<(), Unreadable> {
        let line = lines[index].as_str();
        let next = lines.get(index + 1).map_or("", String::as_str);
        let is_next_time_code = next.contains("-->");
        if index == 0 && line.starts_with("WEBVTT") {
            return Ok(());
        }
        if self.block_line(subtitle, lines, index) {
            return Ok(());
        }
        if index > 1 {
            if is_timestamp_map(line) {
                self.add_seconds = x_timestamp_seconds(line)?;
                return Ok(());
            }
            if line == "WEBVTT" {
                return Ok(());
            }
        }
        self.in_block = false;
        let is_time_code = line.contains("-->");
        let s = with_hours(line, is_time_code);
        let has_text = self.paragraph.as_ref().is_some_and(|p| !p.text.is_empty());
        if is_next_time_code && is_number(&s) && has_text {
            self.numbers += 1;
        } else if index == 1 && is_timestamp_map(&s) {
            self.add_seconds = x_timestamp_seconds(&s)?;
        } else if is_time_code && TIME_CODES.is_match(s.trim_start()) {
            self.start_cue(subtitle, &s);
        } else if self.paragraph.is_some()
            && self.had_empty_line
            && (TIME_CODES_MIDDLE.is_match(next)
                || TIME_CODES_SHORT.is_match(next)
                || TIME_CODES.is_match(next))
        {
            self.numbers += 1;
        } else if let Some(paragraph) = self.paragraph.as_mut() {
            let text = format!("{}{}", self.position_info, line.trim());
            if text.is_empty() {
                self.had_empty_line = true;
            }
            paragraph.text.push_str(&text);
            paragraph.text.push('\n');
            self.position_info.clear();
        }
        Ok(())
    }

    /// `NOTE`, `STYLE` and `REGION` blocks; `true` when the line belongs to
    /// one and is skipped.
    fn block_line(&mut self, subtitle: &LibseSubtitle, lines: &[String], index: usize) -> bool {
        let line = lines[index].as_str();
        let is_block = |name: &str| line == name || line.starts_with(&format!("{name} "));
        let no_paragraphs = subtitle.paragraphs.is_empty();
        if (index > 0 && lines[index - 1].is_empty() && is_block("NOTE"))
            || ((is_block("STYLE") || is_block("REGION")) && no_paragraphs)
        {
            self.in_block = true;
        }
        !line.is_empty() && self.in_block
    }

    /// A time code line: the previous cue ends and a new one starts.
    fn start_cue(&mut self, subtitle: &mut LibseSubtitle, s: &str) {
        if let Some(mut previous) = self.paragraph.take() {
            let trimmed = previous.text.trim_end().len();
            previous.text.truncate(trimmed);
            subtitle.paragraphs.push(previous);
        }
        let joined = s.trim_start().replace("-->", "@");
        let parts: Vec<&str> = joined.split('@').filter(|part| !part.is_empty()).collect();
        let times = parts
            .first()
            .and_then(|start| time_code(start))
            .zip(parts.get(1).and_then(|end| time_code(end)));
        match times {
            Some((mut start, mut end)) => {
                start.total_milliseconds += self.add_seconds * 1000.0;
                end.total_milliseconds += self.add_seconds * 1000.0;
                self.paragraph = Some(Paragraph {
                    number: 0,
                    text: String::new(),
                    start,
                    end,
                });
                self.position_info = position_info(s);
            }
            None => self.error_count += 1,
        }
        self.had_empty_line = false;
    }
}

/// A time code line with the missing hours added (`00:`).
#[must_use]
pub fn with_hours(line: &str, is_time_code: bool) -> String {
    let mut s = line.to_owned();
    if is_time_code && TIME_CODES_MIDDLE.is_match(&s) {
        s = format!("00:{s}");
    }
    if is_time_code && TIME_CODES_SHORT.is_match(&s) {
        s = format!("00:{}", s.replace("--> ", "--> 00:"));
    }
    s
}

fn is_timestamp_map(line: &str) -> bool {
    line.get(..16)
        .is_some_and(|start| start.eq_ignore_ascii_case("X-TIMESTAMP-MAP="))
        && line
            .to_ascii_uppercase()
            .find("MPEGTS:")
            .is_some_and(|at| at > 0)
}

/// `Utilities.IsNumber`: digits, or `NxM`, inside `$£¥%*`.
#[must_use]
pub fn is_number(text: &str) -> bool {
    let trimmed = text.trim_matches(['$', '£', '¥', '%', '*']);
    NUMBER.is_match(trimmed) || EPISODE_NUMBER.is_match(trimmed)
}

/// `GetTimeCodeFromString`: `hh:mm:ss.mmm`, `None` where libse throws.
#[must_use]
pub fn time_code(time: &str) -> Option<TimeCode> {
    let parts: Vec<&str> = time.trim().split([':', '.', ' ']).collect();
    let [hours, minutes, seconds, milliseconds, ..] = parts.as_slice() else {
        return None;
    };
    Some(TimeCode::from_parts(
        dotnet_text::parse_int(hours)?,
        dotnet_text::parse_int(minutes)?,
        dotnet_text::parse_int(seconds)?,
        dotnet_text::parse_int(milliseconds)?,
    ))
}

/// `GetXTimeStampSeconds`: `MPEGTS` over the timescale less `LOCAL`, when
/// between 0 and 25 hours.
fn x_timestamp_seconds(input: &str) -> Result<f64, Unreadable> {
    let s: Vec<char> = input.chars().filter(|c| *c != ' ').collect();
    let text: String = s.iter().collect();
    let upper = text.to_ascii_uppercase();
    let local_start = upper
        .find("LOCAL:")
        .map_or(5, |at| text[..at].chars().count() + 6);
    let local: String = s
        .iter()
        .skip(local_start)
        .take_while(|c| c.is_numeric() || **c == ':' || **c == '.')
        .collect();
    let mut parts: Vec<String> = local.split([':', '.']).map(str::to_owned).collect();
    if parts.len() == 3 {
        parts = format!("00:{local}")
            .split([':', '.'])
            .map(str::to_owned)
            .collect();
    }
    let mut subtract = 0.0;
    if let [hours, minutes, seconds, milliseconds] = parts.as_slice() {
        let part = |value: &str| dotnet_text::parse_int(value).ok_or(Unreadable);
        let time = TimeCode::from_parts(
            part(hours)?,
            part(minutes)?,
            part(seconds)?,
            part(milliseconds)?,
        );
        subtract = time.total_milliseconds / 1000.0;
    }
    let ts_start = upper
        .find("MPEGTS:")
        .map_or(6, |at| text[..at].chars().count() + 7);
    let digits: String = s
        .iter()
        .skip(ts_start)
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if let Ok(number) = digits.parse::<i64>() {
        #[expect(clippy::cast_precision_loss, reason = "a 33-bit timestamp")]
        let seconds = number as f64 / TIMESCALE - subtract;
        if seconds > 0.0 && seconds < 90_000.0 {
            return Ok(seconds);
        }
    }
    Ok(0.0)
}

/// `GetTag`: the value after `tag` up to a space (or just past `%,`).
fn tag_value(s: &str, tag: &str) -> Option<String> {
    let at = s.find(tag)?;
    let mut value = s[at + tag.len()..].trim().to_owned();
    if let Some(end) = value.find("%,") {
        value.truncate(end + 1);
    }
    if let Some(end) = value.find(' ') {
        value.truncate(end);
    }
    Some(value)
}

/// `double.TryParse(value, NumberStyles.AllowDecimalPoint, …)`.
fn decimal(value: &str) -> Option<f64> {
    let valid = !value.is_empty()
        && value.chars().all(|c| c.is_ascii_digit() || c == '.')
        && value.chars().filter(|c| *c == '.').count() <= 1
        && value.chars().any(|c| c.is_ascii_digit());
    valid.then(|| value.parse().ok()).flatten()
}

/// `GetPositionInfo`: the `{\anN}` tag of a cue's `position:` and `line:`.
#[must_use]
pub fn position_info(s: &str) -> String {
    let horizontal = tag_value(s, "position:")
        .filter(|value| value.ends_with('%'))
        .and_then(|value| decimal(value.trim_end_matches('%')));
    let left = horizontal.is_some_and(|number| number < 25.0);
    let right = horizontal.is_some_and(|number| number > 75.0);
    let (mut top, mut middle) = (false, false);
    if let Some(line) = tag_value(s, "line:").filter(|value| !value.is_empty()) {
        let line = line.trim();
        if line.ends_with('%') {
            if let Some(number) = decimal(line.trim_end_matches('%')) {
                top = number < 25.0;
                middle = !top && number < 75.0;
            }
        } else if let Some(number) = decimal(line) {
            top = (0.0..=7.0).contains(&number);
            middle = number > 7.0 && number < 11.0;
        }
    }
    let tag = match (left, right, top, middle) {
        (true, _, true, _) => "{\\an7}",
        (true, _, _, true) => "{\\an4}",
        (true, _, _, _) => "{\\an1}",
        (_, true, true, _) => "{\\an9}",
        (_, true, _, true) => "{\\an6}",
        (_, true, _, _) => "{\\an3}",
        (_, _, true, _) => "{\\an8}",
        (_, _, _, true) => "{\\an5}",
        _ => "",
    };
    tag.to_owned()
}

/// `RemoveWeirdRepeatingHeader`.
fn remove_weird_repeating_header(input: &str) -> String {
    let text = fix_extra_spaces(input);
    let trimmed_end = text.trim_end();
    if let Some(at) = text.find("\nWEBVTT") {
        if trimmed_end.ends_with('}') && text.contains("STYLE") {
            return text[..at].trim().to_owned();
        }
    } else if trimmed_end.ends_with("\nWEBVTT") {
        let at = text.rfind("\nWEBVTT").unwrap_or(text.len());
        return text[..at].trim().to_owned();
    } else if let Some(at) = text.find("\nSTYLE\n")
        && trimmed_end.ends_with('}')
    {
        return text[..at].trim().to_owned();
    }
    text
}

/// `FixExtraSpaces`: runs of spaces become one, and none next to a line
/// break.
#[must_use]
pub fn fix_extra_spaces(input: &str) -> String {
    let mut s: Vec<char> = input.chars().collect();
    let mut k: i64 = -1;
    for i in (0..s.len()).rev() {
        let ch = s[i];
        let i = i64::try_from(i).unwrap_or(i64::MAX);
        if k < 2 {
            if ch == ' ' {
                k = i + 1;
            }
        } else if ch != ' ' {
            let after = usize::try_from(k).ok().and_then(|k| s.get(k)).copied();
            let next_to_break = matches!(ch, '\n' | '\r') || matches!(after, Some('\n' | '\r'));
            let skip = if next_to_break { 1 } else { 2 };
            let count = k - (i + skip);
            if count >= 1 {
                let from = usize::try_from(i + 1).unwrap_or(0);
                let count = usize::try_from(count).unwrap_or(0);
                s.drain(from..from + count);
            }
            k = -1;
        }
    }
    s.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::fix_extra_spaces;
    use super::load;
    use super::position_info;
    use crate::subtitles::libse_subtitle::LibseSubtitle;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn cues_settings_and_entities() {
        let mut subtitle = LibseSubtitle::default();
        let errors = load(
            &mut subtitle,
            &lines(
                "WEBVTT\n\nNOTE a note\nmore\n\n1\n00:01.000 --> 00:02.500 line:10%\nHello &amp; <i>bye</i>\nsecond   line\n\n\
                 00:00:03.000 --> 00:00:04.000\nThird\n",
            ),
        )
        .expect("readable");
        assert_eq!(errors, 0, "{subtitle:?}");
        let texts: Vec<&str> = subtitle
            .paragraphs
            .iter()
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(texts, ["{\\an8}Hello & <i>bye</i>\nsecond line", "Third"]);
        assert_eq!(subtitle.paragraphs[0].start.to_ticks(), 10_000_000);
        assert_eq!(subtitle.paragraphs[0].end.to_ticks(), 25_000_000);
    }

    #[test]
    fn timestamp_map_shifts() {
        let mut subtitle = LibseSubtitle::default();
        load(
            &mut subtitle,
            &lines("WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n\n00:00:01.000 --> 00:00:02.000\nShifted\n"),
        )
        .expect("readable");
        assert_eq!(
            subtitle.paragraphs[0].start.to_ticks(),
            110_000_000,
            "10 s of MPEG-TS clock"
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(fix_extra_spaces("a   b  \nc"), "a b\nc");
        assert_eq!(
            position_info("00:00:01.000 --> 00:00:02.000 position:10% line:0"),
            "{\\an7}"
        );
        assert_eq!(position_info("x --> y align:start"), "");
    }
}
