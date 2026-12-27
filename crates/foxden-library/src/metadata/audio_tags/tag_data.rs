//! `TagData`: one tag block as ATL holds it (`TagData`, `MetadataHolder`):
//! standard fields, additional fields and lyrics, and the date and
//! numbers ATL derives from them.

use std::collections::BTreeMap;

use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use foxden_core::dotnet_date;

use crate::metadata::audio_tags::atl_field::AtlField;

/// ATL's multi-value separator as Jellyfin configures it.
pub const SEPARATOR: char = '\u{1f}';

/// A non-standard field, keyed as ATL keys it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdditionalField {
    pub key: String,
    pub value: String,
}

/// Lyrics as a tag stores them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsSource {
    /// Plain or LRC text (USLT, Vorbis/APE/MP4/Matroska lyrics fields).
    Text(String),
    /// ID3v2 `SYLT`: timestamps in milliseconds and their text.
    Synchronized(Vec<SyncedLine>),
}

/// One `SYLT` phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedLine {
    pub milliseconds: u32,
    pub text: String,
}

/// One tag block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagData {
    fields: BTreeMap<AtlField, String>,
    pub additional: Vec<AdditionalField>,
    pub lyrics: Vec<LyricsSource>,
}

impl TagData {
    /// `SetMetaField`: a mapped field, or an additional one (a later field
    /// with the same key replaces an earlier one).
    pub fn set(&mut self, key: &str, mapped: Option<AtlField>, value: String) {
        match mapped {
            Some(field) => self.integrate(field, value),
            None if !key.is_empty() => {
                self.additional.retain(|field| field.key != key);
                self.additional.push(AdditionalField {
                    key: key.to_owned(),
                    value,
                });
            }
            None => {}
        }
    }

    /// `IntegrateValue`.
    fn integrate(&mut self, field: AtlField, value: String) {
        match field {
            AtlField::Unused => {}
            AtlField::LyricsUnsynchronized => self.lyrics.push(LyricsSource::Text(value)),
            AtlField::RecordingDateOrYear if value.is_empty() => {
                self.fields.insert(AtlField::RecordingYear, String::new());
                self.fields.insert(AtlField::RecordingDate, String::new());
            }
            AtlField::RecordingDateOrYear if value.chars().count() < 5 => {
                self.fields
                    .insert(AtlField::RecordingYear, empty_if_zero(value));
            }
            AtlField::RecordingDateOrYear => {
                self.fields
                    .entry(AtlField::RecordingDate)
                    .or_insert_with(|| empty_if_zero(value));
            }
            AtlField::TrackNumber | AtlField::DiscNumber | AtlField::RecordingYear => {
                self.fields.insert(field, empty_if_zero(value));
            }
            _ => {
                self.fields.insert(field, value);
            }
        }
    }

    /// A standard field's value.
    #[must_use]
    pub fn get(&self, field: AtlField) -> Option<&str> {
        self.fields.get(&field).map(String::as_str)
    }

    /// `MetadataHolder.Date`: the recording date, else year with day and
    /// month, else a digits-only year, year-month or date. `None` stands for
    /// ATL's `DateTime.MinValue`. (ATL drops a time added to a bare year.)
    #[must_use]
    pub fn date(&self) -> Option<DateTime<Utc>> {
        let mut values: Vec<&str> = Vec::new();
        if let Some(dates) = self.get(AtlField::RecordingDate) {
            values = dates.split(SEPARATOR).collect();
            values.sort_by_key(|value| std::cmp::Reverse(value.chars().count()));
            for value in &values {
                if let Some(date) = dotnet_date::parse_date_time(value) {
                    return Some(date);
                }
            }
        }
        let day_month = self.get(AtlField::RecordingDayMonth).unwrap_or_default();
        let year = self.get(AtlField::RecordingYear).unwrap_or_default();
        // Byte slicing below: both must be ASCII (a tag can hold anything).
        if day_month.len() == 4 && year.len() == 4 && day_month.is_ascii() && year.is_ascii() {
            let mut text = format!("{year}-{}-{}", &day_month[2..], &day_month[..2]);
            let time = self.get(AtlField::RecordingTime).unwrap_or_default();
            if time.len() >= 4 && time.is_ascii() {
                let seconds = if time.len() == 6 { &time[4..6] } else { "00" };
                text = format!("{text}T{}:{}:{seconds}", &time[..2], &time[2..4]);
            }
            if let Some(date) = dotnet_date::parse_date_time(&text) {
                return Some(date);
            }
        }
        if let Some(date) = date_from_digits(year) {
            return Some(date);
        }
        values.into_iter().find_map(date_from_digits)
    }

    /// `TrackNumber` through `ParseFirstIntegerPart`; `None` for 0 or none.
    #[must_use]
    pub fn track_number(&self) -> Option<i32> {
        self.number(AtlField::TrackNumberTotal, AtlField::TrackNumber)
    }

    /// `DiscNumber`, likewise.
    #[must_use]
    pub fn disc_number(&self) -> Option<i32> {
        self.number(AtlField::DiscNumberTotal, AtlField::DiscNumber)
    }

    fn number(&self, with_total: AtlField, alone: AtlField) -> Option<i32> {
        let text = self.get(with_total).or_else(|| self.get(alone))?;
        let text = text.trim().split('/').next().unwrap_or_default().trim();
        first_integer(text).filter(|number| *number > 0)
    }
}

/// `ParseFirstIntegerPart`: the first run of ASCII digits (0 past
/// `int.MaxValue`).
fn first_integer(text: &str) -> Option<i32> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some(
        digits
            .parse::<i64>()
            .ok()
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0),
    )
}

/// `TryExtractDateTimeFromDigits`: `yyyy`, `yyyyMM` or `yyyyMMdd`.
fn date_from_digits(text: &str) -> Option<DateTime<Utc>> {
    // Only these lengths are dates; a shorter one (a "99" year tag) must
    // not reach the slices below.
    if !matches!(text.len(), 4 | 6 | 8) || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let part = |range: std::ops::Range<usize>| text[range].parse::<u32>().ok();
    let year = i32::try_from(part(0..4)?)
        .ok()
        .filter(|year| (1..=9999).contains(year))?;
    let (month, day) = match text.len() {
        4 => (1, 1),
        6 => (part(4..6)?, 1),
        8 => (part(4..6)?, part(6..8)?),
        _ => return None,
    };
    // .NET throws for an impossible date; ATL's read then fails.
    Some(
        NaiveDate::from_ymd_opt(year, month, day)?
            .and_hms_opt(0, 0, 0)?
            .and_utc(),
    )
}

fn empty_if_zero(value: String) -> String {
    if value == "0" { String::new() } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(fields: &[(AtlField, &str)]) -> TagData {
        let mut data = TagData::default();
        for (field, value) in fields {
            data.set("", Some(*field), (*value).to_owned());
        }
        data
    }

    fn iso(data: &TagData) -> Option<String> {
        data.date().map(|date| date.to_rfc3339())
    }

    #[test]
    fn dates() {
        let full = data(&[(AtlField::RecordingDate, "2004-05\u{1f}2004-05-12")]);
        assert_eq!(
            iso(&full).as_deref(),
            Some("2004-05-12T00:00:00+00:00"),
            "longest value first"
        );
        let id3v23 = data(&[
            (AtlField::RecordingYear, "2004"),
            (AtlField::RecordingDayMonth, "1205"),
        ]);
        assert_eq!(iso(&id3v23).as_deref(), Some("2004-05-12T00:00:00+00:00"));
        let vorbis_year = data(&[(AtlField::RecordingDateOrYear, "1999")]);
        assert_eq!(
            iso(&vorbis_year).as_deref(),
            Some("1999-01-01T00:00:00+00:00")
        );
        let digits = data(&[(AtlField::RecordingDate, "200405")]);
        assert_eq!(iso(&digits).as_deref(), Some("2004-05-01T00:00:00+00:00"));
        assert_eq!(data(&[]).date(), None);
        for short in ["99", "202", "2"] {
            assert_eq!(
                data(&[(AtlField::RecordingYear, short)]).date(),
                None,
                "a year of {short:?} is no date (and no panic)"
            );
            assert_eq!(
                data(&[(AtlField::RecordingDate, short)]).date(),
                None,
                "a date of {short:?}"
            );
        }
        let not_ascii = data(&[
            (AtlField::RecordingYear, "2004"),
            (AtlField::RecordingDayMonth, "1\u{e9}2"),
        ]);
        assert_eq!(
            iso(&not_ascii).as_deref(),
            Some("2004-01-01T00:00:00+00:00"),
            "a day and month that is not digits is skipped, not sliced"
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(
            data(&[(AtlField::TrackNumberTotal, " 03/12")]).track_number(),
            Some(3)
        );
        assert_eq!(
            data(&[(AtlField::TrackNumber, "A7b")]).track_number(),
            Some(7)
        );
        assert_eq!(data(&[(AtlField::TrackNumber, "0")]).track_number(), None);
        assert_eq!(
            data(&[(AtlField::DiscNumberTotal, "99999999999")]).disc_number(),
            None,
            "past i32"
        );
    }

    #[test]
    fn additional_fields_replace() {
        let mut tag = TagData::default();
        tag.set("ARTISTS", None, "A".to_owned());
        tag.set("ARTISTS", None, "B".to_owned());
        assert_eq!(
            tag.additional,
            [AdditionalField {
                key: "ARTISTS".to_owned(),
                value: "B".to_owned()
            }]
        );
    }
}
