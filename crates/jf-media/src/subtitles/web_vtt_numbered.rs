//! The `WebVTTFileWithLineNumber` loader of libse 4.0.12 ("WEBVTT FILE"
//! with numbered cues), which `SubtitleEditParser` tries after `WebVTT`
//! when that reported errors. It does not clear what `WebVTT` read; without
//! a header it drops all paragraphs but its last cue.

use std::sync::LazyLock;

use jf_core::dotnet_text;
use regex::Regex;

use crate::subtitles::html_decode;
use crate::subtitles::libse_subtitle::LibseSubtitle;
use crate::subtitles::libse_subtitle::Paragraph;
use crate::subtitles::web_vtt;
use crate::subtitles::web_vtt::TIME_CODES;
use crate::subtitles::web_vtt::TIME_CODES_MIDDLE;
use crate::subtitles::web_vtt::TIME_CODES_SHORT;

static WEB_VTT_COLOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<c.[a-z]*>").expect("a fixed pattern compiles"));
static WEB_VTT_COLOR_HEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<c.[a-z0123456789]*>").expect("a fixed pattern compiles"));

/// Class names `ColorWebVttToHtml` leaves alone.
const KNOWN_LANGUAGES: [&str; 10] = [
    "arabic",
    "hebrew",
    "simplifiedchinese",
    "traditionalchinese",
    "thai",
    "korean",
    "Japanese",
    "hungarian",
    "czech",
    "vietnamese",
];

/// The loader's running state.
#[derive(Debug, Default)]
struct Loader {
    paragraph: Option<Paragraph>,
    position_info: String,
    had_empty_line: bool,
    numbers: usize,
    error_count: usize,
}

/// `WebVTTFileWithLineNumber.LoadSubtitle` into `subtitle`; the error
/// count.
pub fn load(subtitle: &mut LibseSubtitle, lines: &[String]) -> usize {
    let mut loader = Loader::default();
    for index in 0..lines.len() {
        loader.line(subtitle, lines, index);
    }
    if subtitle.header.is_none() {
        subtitle.paragraphs.clear();
        loader.error_count += 1;
    }
    if let Some(mut last) = loader.paragraph.take() {
        let trimmed = last.text.trim_end().len();
        last.text.truncate(trimmed);
        subtitle.paragraphs.push(last);
    }
    for paragraph in &mut subtitle.paragraphs {
        paragraph.text = html_decode::html_decode(&color_to_html(&paragraph.text));
    }
    let count = subtitle.paragraphs.len();
    if loader.numbers == 0 || (loader.numbers < count / 2 && !web_vtt::is_mine(lines)) {
        loader.error_count = count + 1;
    }
    subtitle.renumber();
    loader.error_count
}

impl Loader {
    fn line(&mut self, subtitle: &mut LibseSubtitle, lines: &[String], index: usize) {
        let line = lines[index].as_str();
        let next = lines.get(index + 1).map_or("", String::as_str);
        let is_next_time_code = next.contains("-->");
        let is_time_code = line.contains("-->");
        let s = web_vtt::with_hours(line, is_time_code);
        let numbered = is_next_time_code && web_vtt::is_number(&s);
        if numbered {
            self.numbers += 1;
        }
        let has_text = self.paragraph.as_ref().is_some_and(|p| !p.text.is_empty());
        if numbered && has_text {
        } else if is_time_code && TIME_CODES.is_match(&s) {
            self.start_cue(subtitle, &s);
        } else if subtitle.paragraphs.is_empty() && line.trim() == "WEBVTT FILE" {
            subtitle.header = Some("WEBVTT FILE".to_owned());
        } else if self.paragraph.is_some()
            && self.had_empty_line
            && dotnet_text::parse_int(&line.replace('-', "")).is_some()
            && (TIME_CODES_MIDDLE.is_match(next)
                || TIME_CODES_SHORT.is_match(next)
                || TIME_CODES.is_match(next))
        {
        } else if let Some(paragraph) = self.paragraph.as_mut() {
            let text = format!("{}{}", self.position_info, line.trim());
            if text.is_empty() {
                self.had_empty_line = true;
            }
            paragraph.text.push_str(&text);
            paragraph.text.push('\n');
            self.position_info.clear();
        }
    }

    fn start_cue(&mut self, subtitle: &mut LibseSubtitle, s: &str) {
        if let Some(mut previous) = self.paragraph.take() {
            let trimmed = previous.text.trim_end().len();
            previous.text.truncate(trimmed);
            subtitle.paragraphs.push(previous);
        }
        let joined = s.replace("-->", "@");
        let parts: Vec<&str> = joined.split('@').filter(|part| !part.is_empty()).collect();
        let times = parts
            .first()
            .and_then(|start| web_vtt::time_code(start))
            .zip(parts.get(1).and_then(|end| web_vtt::time_code(end)));
        match times {
            Some((start, end)) => {
                self.paragraph = Some(Paragraph {
                    number: 0,
                    text: String::new(),
                    start,
                    end,
                });
                self.position_info = web_vtt::position_info(s);
            }
            None => self.error_count += 1,
        }
        self.had_empty_line = false;
    }
}

/// `ColorWebVttToHtml`: `<c.red>…</c>` as `<font color="red">…</font>`.
fn color_to_html(text: &str) -> String {
    let named = run_color_regex(text, &WEB_VTT_COLOR);
    run_color_regex(&named, &WEB_VTT_COLOR_HEX)
}

fn run_color_regex(input: &str, regex: &Regex) -> String {
    let mut res = input.to_owned();
    let mut from = 0;
    while let Some(found) = regex.find_at(&res, from) {
        let (index, matched) = (found.start(), found.as_str().to_owned());
        let len = matched.chars().count();
        let inner: String = matched
            .chars()
            .skip(3)
            .take(len.saturating_sub(4))
            .collect();
        let value = if matched.starts_with("<c.color") && len == 15 && matched.ends_with('>') {
            format!(
                "#{}",
                matched.chars().skip(8).take(len - 9).collect::<String>()
            )
        } else {
            inner
        };
        if !KNOWN_LANGUAGES.contains(&value.as_str()) {
            let font = format!("<font color=\"{value}\">");
            res.replace_range(index..index + matched.len(), &font);
            if let Some(end) = find_ignoring_case(&res, "</c>", index) {
                res.replace_range(end..end + 4, "</font>");
            } else {
                let closing = format!("</c.{value}>");
                if let Some(end) = find_ignoring_case(&res, &closing, index) {
                    res.replace_range(end..end + closing.len(), "</font>");
                }
            }
        }
        from = index + 1;
    }
    res
}

/// `IndexOf(needle, from, OrdinalIgnoreCase)` for an ASCII-cased needle.
fn find_ignoring_case(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower
        .get(from..)?
        .find(&needle.to_ascii_lowercase())
        .map(|at| at + from)
}

#[cfg(test)]
mod tests {
    use super::color_to_html;

    #[test]
    fn colors() {
        assert_eq!(
            color_to_html("<c.red>hi</c> x"),
            "<font color=\"red\">hi</font> x"
        );
        assert_eq!(
            color_to_html("<c.japanese>a</c>"),
            "<font color=\"japanese\">a</font>"
        );
        assert_eq!(
            color_to_html("<c.Japanese>a</c>"),
            "<c.Japanese>a</c>",
            "[a-z]* stops at J"
        );
    }
}
