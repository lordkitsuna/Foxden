//! Reading ffprobe's text values the way Jellyfin's C# does: tags looked
//! up ignoring case, numbers parsed like `int.TryParse`.

use std::collections::BTreeMap;

/// The value of `key` in `tags`, ignoring case (Jellyfin copies tags into
/// `OrdinalIgnoreCase` dictionaries).
#[must_use]
pub fn tag<'a>(tags: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    if let Some(value) = tags.get(key) {
        return Some(value);
    }
    for (name, value) in tags {
        if jf_core::ordinal_ignore_case::eq(name, key) {
            return Some(value);
        }
    }
    None
}

/// C#'s `string.IsNullOrWhiteSpace` for a present string.
#[must_use]
pub fn is_blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// `int.TryParse` with `NumberStyles.Integer`: surrounding white space and
/// a sign allowed.
#[must_use]
pub fn parse_int(text: &str) -> Option<i32> {
    integer_text(text)?.parse().ok()
}

/// `long.TryParse` with `NumberStyles.Integer`.
#[must_use]
pub fn parse_long(text: &str) -> Option<i64> {
    integer_text(text)?.parse().ok()
}

/// `text` without the white space `NumberStyles.Integer` allows around a
/// number, when what is left is an optionally signed run of digits.
#[must_use]
pub fn integer_text(text: &str) -> Option<&str> {
    let trimmed = text.trim_matches(|c: char| matches!(c, '\t'..='\r' | ' '));
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(trimmed)
}

/// `TimeSpan.TryParse` in the invariant format
/// (`[-]d` or `[-][d.]hh:mm[:ss[.fffffff]]`) as seconds. Unlike .NET,
/// fractions past seven digits (mkvmerge writes nine) are cut to 100 ns
/// ticks instead of failing (ADR 0012).
#[must_use]
pub fn parse_time_span(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let (negative, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    let seconds = if body.contains(':') {
        clock_seconds(body)?
    } else {
        f64::from(digits(body, u32::MAX)?) * 86_400.0
    };
    Some(if negative { -seconds } else { seconds })
}

/// `[d.]hh:mm[:ss[.fffffff]]` as seconds.
fn clock_seconds(body: &str) -> Option<f64> {
    let (days, clock) = match body.split_once(':') {
        Some((head, _)) if head.contains('.') => {
            let (days, rest) = body.split_once('.')?;
            (digits(days, u32::MAX)?, rest)
        }
        _ => (0, body),
    };
    let mut parts = clock.split(':');
    let hours = digits(parts.next()?, 23)?;
    let minutes = digits(parts.next()?, 59)?;
    let (seconds, fraction) = match parts.next() {
        Some(last) => match last.split_once('.') {
            Some((whole, fraction)) => (digits(whole, 59)?, fraction_seconds(fraction)?),
            None => (digits(last, 59)?, 0.0),
        },
        None => (0, 0.0),
    };
    if parts.next().is_some() {
        return None;
    }
    let whole = u64::from(days) * 86_400 + u64::from(hours) * 3_600 + u64::from(minutes) * 60;
    #[expect(
        clippy::cast_precision_loss,
        reason = "TimeSpan ticks fit a double's precision for real durations"
    )]
    let whole = (whole + u64::from(seconds)) as f64;
    Some(whole + fraction)
}

/// A run of decimal digits no greater than `max`.
fn digits(text: &str, max: u32) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|value| *value <= max)
}

/// Fraction digits as seconds, to whole 100 ns ticks.
fn fraction_seconds(text: &str) -> Option<f64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let text = text.get(..7).unwrap_or(text);
    let ticks = digits(text, u32::MAX)?;
    let scale = 10_u32.pow(u32::try_from(text.len()).ok()?);
    Some(f64::from(ticks) / f64::from(scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_like_int_try_parse() {
        assert_eq!(parse_int(" +42 "), Some(42));
        assert_eq!(parse_int("-7"), Some(-7));
        assert_eq!(parse_int("4.0"), None);
        assert_eq!(parse_int("3000000000"), None, "beyond i32");
        assert_eq!(parse_long("3000000000"), Some(3_000_000_000));
    }

    #[test]
    fn time_spans() {
        assert_eq!(parse_time_span("00:01:02.5"), Some(62.5));
        assert_eq!(parse_time_span("1.02:00:00"), Some(93_600.0));
        assert_eq!(parse_time_span("3"), Some(259_200.0), "days only");
        assert_eq!(
            parse_time_span("00:00:01.123456789"),
            Some(1.123_456_7),
            "mkvmerge's nine digits, cut to ticks (ADR 0012)"
        );
        assert_eq!(parse_time_span("24:00:00"), None);
    }

    #[test]
    fn tags_ignore_case() {
        let tags = BTreeMap::from([("BPS-eng".to_owned(), "1000".to_owned())]);
        assert_eq!(tag(&tags, "bps-ENG"), Some("1000"));
    }
}
