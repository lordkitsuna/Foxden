//! `AdvancedSubStationAlpha.GetFormattedText` of libse 4.0.12: ASS
//! override tags as HTML-like tags (`{\i1}` as `<i>`, `{\fnArial}` as
//! `<font face="Arial">`, colours as `<font color="#rrggbb">`). Text with
//! tags it cannot express (`\pos`, `\move`, karaoke, …) keeps its
//! font, size and colour tags; italic, underline and bold always convert.

use crate::subtitles::substation_alpha;

/// Tags that leave font, size and colour tags as they are.
const UNSUPPORTED_TAGS: [&str; 28] = [
    "\\alpha", "\\be0", "\\be1", "\\bord", "\\blur", "\\clip", "\\fad", "\\fa", "\\fade", "\\fscx",
    "\\fscy", "\\fr", "\\iclip", "\\k", "\\K", "\\kf", "\\ko", "\\move", "\\org", "\\p", "\\pos",
    "\\s0", "\\s1", "\\t(", "\\xbord", "\\ybord", "\\xshad", "\\yshad",
];

/// A tag pair handled like `{\fn…}…{\fn}`.
#[derive(Debug, Clone, Copy)]
struct FontTag {
    /// `{\fn`, `{\fs`.
    open: &'static str,
    /// `{\fn}`, `{\fs}`.
    close: &'static str,
    /// The `<font>` attribute.
    attribute: &'static str,
    /// The value must be a decimal number.
    numeric: bool,
}

/// A colour tag (`{\c&H…}` or `{\1c&H…}`).
#[derive(Debug, Clone, Copy)]
struct ColorTag {
    open: &'static str,
    close: &'static str,
    next: &'static str,
    /// Characters from the tag's start to its value.
    value_offset: usize,
}

/// The text, `None` where libse throws (a colour sub-tag too short).
#[must_use]
pub fn formatted_text(input: &str) -> Option<String> {
    let mut text = substation_alpha::normalize_new_lines(input);
    if !contains_unsupported_tags(&text) {
        for _ in 0..10 {
            if let Some(start) = text.find("{\\i1\\") {
                text.replace_range(start..start + 4, "<i>{");
            }
            for tag in [
                FontTag {
                    open: "{\\fn",
                    close: "{\\fn}",
                    attribute: "face",
                    numeric: false,
                },
                FontTag {
                    open: "{\\fs",
                    close: "{\\fs}",
                    attribute: "size",
                    numeric: true,
                },
            ] {
                font_tag(&mut text, tag)?;
            }
            color_tag(
                &mut text,
                ColorTag {
                    open: "{\\c",
                    close: "{\\c}",
                    next: "{\\c&",
                    value_offset: 4,
                },
            )?;
            color_tag(
                &mut text,
                ColorTag {
                    open: "{\\1c",
                    close: "{\\1c}",
                    next: "{\\1c&",
                    value_offset: 5,
                },
            )?;
        }
    }
    for (letter, open, close) in [
        ('i', "<i>", "</i>"),
        ('u', "<u>", "</u>"),
        ('b', "<b>", "</b>"),
    ] {
        text = text
            .replace(&format!("{{\\{letter}1}}"), open)
            .replace(&format!("{{\\{letter}0}}"), close)
            .replace(&format!("{{\\{letter}}}"), close);
        if text.matches(open).count() > text.matches(close).count() {
            text.push_str(close);
        }
    }
    Some(text)
}

/// `ContainsUnsupportedTags`.
fn contains_unsupported_tags(text: &str) -> bool {
    if !text.contains("{\\") {
        return false;
    }
    UNSUPPORTED_TAGS.iter().any(|tag| text.contains(tag))
}

/// `text.IndexOf(pattern, from)` as a byte offset.
fn find_from(text: &str, pattern: &str, from: usize) -> Option<usize> {
    text.get(from..)?.find(pattern).map(|at| at + from)
}

/// The tag at `start` (`{\x…}`) closing at the next `}`.
fn tag_end(text: &str, start: usize) -> Option<usize> {
    find_from(text, "}", start)
}

fn font_tag(text: &mut String, tag: FontTag) -> Option<()> {
    let Some(start) = text.find(tag.open) else {
        return Some(());
    };
    let Some(end) = tag_end(text, start) else {
        return Some(());
    };
    if text[start..].starts_with(tag.close) {
        return Some(());
    }
    let value = &text[start + tag.open.len()..end];
    let SubTags {
        main,
        extra,
        unknown,
        italic,
    } = SubTags::split(value)?;
    if tag.numeric && !is_decimal(&main) {
        return Some(());
    }
    text.replace_range(start..=end, "");
    let italic_tag = if italic { "<i>" } else { "" };
    let opening = format!(
        "<font {}=\"{main}\"{extra}>{unknown}{italic_tag}",
        tag.attribute
    );
    text.insert_str(start, &opening);
    if let Some(close) = find_from(text, tag.close, start).filter(|at| *at > 0) {
        text.replace_range(close..close + tag.close.len(), "</font>");
    } else if let Some(next) = find_from(text, tag.open, start).filter(|at| *at > 0) {
        text.insert_str(next, "</font>");
    } else if let Some(reset) = find_from(text, "{\\c}", start).filter(|at| *at > 0)
        && find_from(text, "{\\", start).is_some_and(|any| any >= reset)
    {
        text.insert_str(reset, "</font>");
    } else {
        text.push_str("</font>");
    }
    Some(())
}

fn color_tag(text: &mut String, tag: ColorTag) -> Option<()> {
    let Some(start) = text.find(tag.open) else {
        return Some(());
    };
    let Some(end) = tag_end(text, start) else {
        return Some(());
    };
    let rest = &text[start..];
    if rest.starts_with(tag.close) || (tag.value_offset == 4 && rest.starts_with("{\\clip")) {
        return Some(());
    }
    let value_start = char_offset(text, start, tag.value_offset)?;
    let value = text.get(value_start..end)?.to_owned();
    let SubTags {
        main,
        extra,
        unknown,
        italic,
    } = SubTags::split(&value)?;
    let color = html_color(&main);
    text.replace_range(start..=end, "");
    let italic_tag = if italic { "<i>" } else { "" };
    text.insert_str(
        start,
        &format!("<font color=\"{color}\"{extra}>{unknown}{italic_tag}"),
    );
    let close = find_from(text, tag.close, start);
    let next = find_from(text, tag.next, start).filter(|at| *at > 0);
    match (next, close) {
        (Some(next), close) if close.is_none_or(|close| next < close) => {
            text.insert_str(next, "</font>");
        }
        (_, Some(close)) if close > 0 => {
            text.replace_range(close..close + tag.close.len(), "</font>");
        }
        _ => text.push_str("</font>"),
    }
    Some(())
}

/// The byte offset `count` characters after `start`.
fn char_offset(text: &str, start: usize, count: usize) -> Option<usize> {
    let mut offset = start;
    let mut chars = text.get(start..)?.chars();
    for _ in 0..count {
        offset += chars.next()?.len_utf8();
    }
    Some(offset)
}

/// `float.TryParse(value, NumberStyles.AllowDecimalPoint, …)`.
fn is_decimal(value: &str) -> bool {
    let digits = value.chars().filter(char::is_ascii_digit).count();
    let points = value.chars().filter(|c| *c == '.').count();
    digits > 0 && points <= 1 && digits + points == value.chars().count()
}

/// An ASS `&HBBGGRR&` colour as `#rrggbb` (more digits stay in front).
fn html_color(value: &str) -> String {
    let stripped: String = value.chars().filter(|c| *c != '&').collect();
    let trimmed = stripped.trim_start_matches('H');
    let mut digits: Vec<char> = trimmed.chars().collect();
    while digits.len() < 6 {
        digits.insert(0, '0');
    }
    let len = digits.len();
    let mut color = String::from("#");
    color.extend(&digits[..len - 6]);
    color.extend(&digits[len - 2..]);
    color.extend(&digits[len - 4..len - 2]);
    color.extend(&digits[len - 6..len - 4]);
    color.to_lowercase()
}

/// `CheckAndAddSubTags`: a tag value with further tags after `\`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SubTags {
    /// The tag's own value.
    main: String,
    /// ` size="…"`, ` face="…"`, ` color="…"` for known sub-tags.
    extra: String,
    /// `{\…}` with the unknown sub-tags, or empty.
    unknown: String,
    italic: bool,
}

impl SubTags {
    /// `None` where libse throws.
    fn split(value: &str) -> Option<Self> {
        let mut tags = Self {
            main: value.to_owned(),
            ..Self::default()
        };
        let Some(split) = value.find('\\').filter(|at| *at > 0) else {
            return Some(tags);
        };
        tags.main = value[..split].to_owned();
        let mut rest = value[split..].trim_start_matches('\\').to_owned();
        for _ in 0..10 {
            rest = tags.take(&rest)?;
        }
        if !tags.unknown.is_empty() {
            tags.unknown = format!("{{{}}}", tags.unknown);
        }
        Some(tags)
    }

    /// Takes the first sub-tag of `rest`; what remains.
    fn take(&mut self, rest: &str) -> Option<String> {
        let len = rest.chars().count();
        let (head, tail) = match rest.find('\\').filter(|at| *at > 0) {
            Some(split) => (
                &rest[..split],
                rest[split..].trim_start_matches('\\').to_owned(),
            ),
            None => (rest, String::new()),
        };
        if (rest.starts_with("fs") || rest.starts_with("fn")) && len > 2 {
            let attribute = if rest.starts_with("fs") {
                "size"
            } else {
                "face"
            };
            self.extra
                .push_str(&format!(" {attribute}=\"{}\"", &head[2..]));
            Some(tail)
        } else if rest.starts_with('c') && len > 2 {
            let value = head.get(2..).filter(|_| head.chars().count() >= 2)?;
            self.extra
                .push_str(&format!(" color=\"{}\"", html_color(value)));
            Some(tail)
        } else if rest.starts_with("i1") {
            self.italic = true;
            Some(tail)
        } else if rest.contains('\\') {
            self.unknown.push('\\');
            self.unknown.push_str(head);
            Some(tail)
        } else if !rest.is_empty() {
            self.unknown.push('\\');
            self.unknown.push_str(rest);
            Some(String::new())
        } else {
            Some(String::new())
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn tags_become_html() {
        assert_eq!(
            super::formatted_text("{\\i1}a{\\i0} b").as_deref(),
            Some("<i>a</i> b")
        );
        assert_eq!(
            super::formatted_text("{\\fnArial\\fs20}x{\\fn}y").as_deref(),
            Some("<font face=\"Arial\" size=\"20\">x</font>y")
        );
        assert_eq!(
            super::formatted_text("{\\c&H0000FF&}red").as_deref(),
            Some("<font color=\"#ff0000\">red</font>")
        );
        assert_eq!(
            super::formatted_text("{\\pos(1,2)}{\\c&HFF&}kept\\Nnext{\\b1}bold").as_deref(),
            Some("{\\pos(1,2)}{\\c&HFF&}kept\nnext<b>bold</b>"),
            "unsupported tags stop the font and colour conversion"
        );
        assert_eq!(
            super::formatted_text("{\\c&HFF&\\c\\xy}z"),
            None,
            "a one-letter colour sub-tag throws"
        );
    }
}
