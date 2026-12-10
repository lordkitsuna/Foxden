//! Dates read like .NET's `DateTime.TryParse` (invariant culture, assumed
//! UTC) for the forms taggers and NFO writers use, and
//! `TryParseExact("yyyy")`.

use chrono::DateTime;
use chrono::FixedOffset;
use chrono::NaiveDate;
use chrono::NaiveDateTime;
use chrono::NaiveTime;
use chrono::Utc;

/// Date and time layouts without an offset, tried in order.
const LOCAL_LAYOUTS: [&str; 6] = [
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M",
    "%m/%d/%Y %H:%M:%S",
    "%Y/%m/%d %H:%M:%S",
];
/// Date-only layouts.
const DATE_LAYOUTS: [&str; 3] = ["%Y-%m-%d", "%m/%d/%Y", "%Y/%m/%d"];

/// The date in `text`, as UTC, by `TryParse` and then `TryParseExact`
/// with `yyyy`; text without an offset is taken as UTC. .NET accepts
/// more forms than these (month names, two-digit years); taggers write
/// ISO 8601 (`2004`, `2004-05`, `2004-05-12`, `2004-05-12T10:00:00Z`).
#[must_use]
pub fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    parse_date_time(text).or_else(|| {
        let year = text.trim();
        let digits = year.len() == 4 && year.bytes().all(|byte| byte.is_ascii_digit());
        let date = NaiveDate::from_ymd_opt(year.parse().ok().filter(|_| digits)?, 1, 1)?;
        Some(date.and_time(NaiveTime::MIN).and_utc())
    })
}

/// `DateTime.TryParse` alone: a bare year is not a date.
#[must_use]
pub fn parse_date_time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(time) = DateTime::<FixedOffset>::parse_from_rfc3339(text) {
        return Some(time.with_timezone(&Utc));
    }
    if let Some(zoned) = text.strip_suffix(['Z', 'z']) {
        return naive(zoned).map(|time| time.and_utc());
    }
    for layout in [
        "%Y-%m-%dT%H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
    ] {
        if let Ok(time) = DateTime::parse_from_str(text, layout) {
            return Some(time.with_timezone(&Utc));
        }
    }
    if let Some(time) = naive(text) {
        return Some(time.and_utc());
    }
    year_month(text).map(|date| date.and_time(NaiveTime::MIN).and_utc())
}

/// A date and time, or a date at midnight, without an offset.
fn naive(text: &str) -> Option<NaiveDateTime> {
    for layout in LOCAL_LAYOUTS {
        if let Ok(time) = NaiveDateTime::parse_from_str(text, layout) {
            return Some(time);
        }
    }
    for layout in DATE_LAYOUTS {
        if let Ok(date) = NaiveDate::parse_from_str(text, layout) {
            return date.and_hms_opt(0, 0, 0);
        }
    }
    None
}

/// `DateTime.TryParseExact(text, "yyyy-MM-dd")`, assumed UTC: exactly
/// four, two and two digits, nothing around them.
#[must_use]
pub fn parse_iso_date(text: &str) -> Option<DateTime<Utc>> {
    let bytes = text.as_bytes();
    let digits_at = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !digits_at(0..4)
        || !digits_at(5..7)
        || !digits_at(8..10)
    {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(
        text[..4].parse().ok()?,
        text[5..7].parse().ok()?,
        text[8..].parse().ok()?,
    )?;
    Some(date.and_time(NaiveTime::MIN).and_utc())
}

/// `yyyy-MM`, the first of the month.
fn year_month(text: &str) -> Option<NaiveDate> {
    let (year, month) = text.split_once('-')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if year.len() != 4 || !(1..=2).contains(&month.len()) || !digits(year) || !digits(month) {
        return None;
    }
    NaiveDate::from_ymd_opt(year.parse().ok()?, month.parse().ok()?, 1)
}

/// The ticks of the Unix epoch.
const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

/// .NET's `DateTime.MinValue` (0001-01-01), the date of a value without
/// one.
///
/// # Panics
/// Never: the date is in chrono's range.
#[must_use]
pub fn min_value() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(-62_135_596_800, 0).expect("0001-01-01 is a valid date")
}

/// `DateTime.Ticks`: 100-nanosecond intervals since 0001-01-01.
#[must_use]
pub fn ticks(time: DateTime<Utc>) -> i64 {
    let seconds = time.timestamp();
    let hundreds = i64::from(time.timestamp_subsec_nanos() / 100);
    UNIX_EPOCH_TICKS + seconds * 10_000_000 + hundreds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iso(text: &str) -> Option<String> {
        parse_date(text).map(|time| time.to_rfc3339())
    }

    #[test]
    fn tag_dates() {
        assert_eq!(iso("2004").as_deref(), Some("2004-01-01T00:00:00+00:00"));
        assert_eq!(iso("2004-05").as_deref(), Some("2004-05-01T00:00:00+00:00"));
        assert_eq!(
            iso("2004-05-12").as_deref(),
            Some("2004-05-12T00:00:00+00:00")
        );
        assert_eq!(
            iso("2026-11-20T13:57:00.000000Z").as_deref(),
            Some("2026-11-20T13:57:00+00:00")
        );
        assert_eq!(
            iso("2004-05-12T10:00:00+02:00").as_deref(),
            Some("2004-05-12T08:00:00+00:00")
        );
        assert_eq!(
            iso("2004-05-12 10:00:00").as_deref(),
            Some("2004-05-12T10:00:00+00:00")
        );
        assert_eq!(
            iso("05/12/2004").as_deref(),
            Some("2004-05-12T00:00:00+00:00")
        );
        assert_eq!(iso("not a date"), None);
        assert_eq!(iso("20040512"), None);
        assert!(parse_iso_date("2008-01-08").is_some(), "exact form");
        assert_eq!(parse_iso_date("2008-1-08"), None, "two-digit month");
        assert_eq!(parse_iso_date(" 2008-01-08"), None, "no white space");
        assert_eq!(
            parse_date_time("2004"),
            None,
            "TryParse alone takes no bare year"
        );
    }

    #[test]
    fn ticks_count_from_year_one() {
        let epoch = DateTime::<Utc>::from_timestamp(0, 0).expect("epoch");
        assert_eq!(ticks(epoch), 621_355_968_000_000_000);
        let later = DateTime::<Utc>::from_timestamp(1, 250).expect("time");
        assert_eq!(
            ticks(later),
            621_355_968_010_000_002,
            "100 ns steps, truncated"
        );
    }
}
