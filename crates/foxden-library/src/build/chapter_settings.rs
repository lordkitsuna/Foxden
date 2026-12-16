//! `ChapterSettings`: what a probed video's chapters get besides what the
//! file says (Jellyfin's `FFProbeVideoInfo`): dummy chapters every
//! `DummyChapterDuration` seconds for a video without any, and names for
//! chapters without one or named like a time ("Chapter 3", localized).

use foxden_core::Chapter;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

/// `TimeSpan.MaxValue.Days`.
const MAX_DAYS: u32 = 10_675_199;
/// .NET ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// The longest run time dummy chapters are made for (longer files are
/// likely broken): twelve hours.
const DUMMY_RUN_TIME_LIMIT: i64 = 12 * 3600 * TICKS_PER_SECOND;

/// The server settings chapters follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSettings {
    /// `DummyChapterDuration` in seconds; zero or less makes none.
    pub dummy_duration_seconds: i32,
    /// `UICulture`, for the chapter name phrase.
    pub ui_culture: String,
}

impl Default for ChapterSettings {
    fn default() -> Self {
        Self {
            dummy_duration_seconds: 0,
            ui_culture: "en-US".to_owned(),
        }
    }
}

impl ChapterSettings {
    /// Completes a probed video's `chapters` (`streams` its streams,
    /// `run_time` in ticks as probed): dummy chapters when it has none and
    /// a video stream, then names.
    pub fn complete(
        &self,
        chapters: &mut Vec<Chapter>,
        streams: &[MediaStream],
        run_time: Option<i64>,
    ) {
        let has_video = streams
            .iter()
            .any(|stream| stream.kind == MediaStreamType::Video);
        if chapters.is_empty() && has_video && self.dummy_duration_seconds > 0 {
            *chapters = self.dummy_chapters(run_time.unwrap_or(0));
        }
        let phrase =
            foxden_core::localization::localized_string("ChapterNameValue", &self.ui_culture);
        for (index, chapter) in chapters.iter_mut().enumerate() {
            let unnamed = chapter
                .name
                .as_deref()
                .is_none_or(|name| name.trim().is_empty() || is_time_span(name));
            if unnamed {
                chapter.name = Some(phrase.replace("{0}", &(index + 1).to_string()));
            }
        }
    }

    /// `CreateDummyChapters`: one chapter every duration from the start,
    /// as many as fit whole in the run time; none for a run time not
    /// longer than one chapter or past twelve hours (Jellyfin fails that
    /// probe; here it is logged).
    fn dummy_chapters(&self, run_time: i64) -> Vec<Chapter> {
        let duration = i64::from(self.dummy_duration_seconds) * TICKS_PER_SECOND;
        if !(0..=DUMMY_RUN_TIME_LIMIT).contains(&run_time) {
            tracing::warn!(run_time, "No dummy chapters: the run time is invalid");
            return Vec::new();
        }
        if run_time <= duration {
            return Vec::new();
        }
        let mut chapters = Vec::new();
        for position in 0..run_time / duration {
            chapters.push(Chapter {
                start_position_ticks: position * duration,
                ..Chapter::default()
            });
        }
        chapters
    }
}

/// Whether .NET's `TimeSpan.TryParse` reads `text`: `[-]d`, or
/// `[-][d.]hh:mm[:ss[.fffffff]]`, or `[-]d:hh:mm:ss[.fffffff]`, with days up
/// to `TimeSpan.MaxValue`'s, hours below 24, minutes and seconds below 60,
/// and surrounding white space allowed. The invariant culture's forms are
/// followed (Jellyfin uses the server's culture, whose decimal separator
/// may differ); .NET's rarer `hh:mm:.fffffff` is not.
fn is_time_span(text: &str) -> bool {
    let text = text.trim();
    let text = text.strip_prefix('-').unwrap_or(text);
    let parts: Vec<&str> = text.split(':').collect();
    match parts.as_slice() {
        [days] => is_days(days),
        [hours, minutes] => leading_days_and_hours(hours) && is_below(minutes, 60),
        [hours, minutes, seconds] => {
            leading_days_and_hours(hours) && is_below(minutes, 60) && is_seconds(seconds)
        }
        [days, hours, minutes, seconds] => {
            is_days(days) && is_below(hours, 24) && is_below(minutes, 60) && is_seconds(seconds)
        }
        _ => false,
    }
}

/// `[d.]hh`.
fn leading_days_and_hours(text: &str) -> bool {
    match text.split_once('.') {
        Some((days, hours)) => is_days(days) && is_below(hours, 24),
        None => is_below(text, 24),
    }
}

/// `ss[.fffffff]`.
fn is_seconds(text: &str) -> bool {
    match text.split_once('.') {
        Some((seconds, fraction)) => {
            is_below(seconds, 60) && (1..=7).contains(&fraction.len()) && is_number(fraction)
        }
        None => is_below(text, 60),
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_days(text: &str) -> bool {
    is_number(text)
        && text
            .parse::<u64>()
            .is_ok_and(|days| days <= u64::from(MAX_DAYS))
}

fn is_below(text: &str, limit: u32) -> bool {
    is_number(text)
        && text
            .parse::<u64>()
            .is_ok_and(|value| value < u64::from(limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video() -> [MediaStream; 1] {
        [MediaStream::new(0, MediaStreamType::Video)]
    }

    #[test]
    fn names_follow_the_ui_culture() {
        let settings = ChapterSettings {
            ui_culture: "de".to_owned(),
            ..ChapterSettings::default()
        };
        let mut chapters = vec![named(None)];
        settings.complete(&mut chapters, &video(), None);
        assert_eq!(chapters[0].name.as_deref(), Some("Kapitel 1"));
    }

    fn named(name: Option<&str>) -> Chapter {
        Chapter {
            name: name.map(str::to_owned),
            ..Chapter::default()
        }
    }

    #[test]
    fn times_read_as_time_spans() {
        for time in [
            "00:05:00",
            "00:05:00.000",
            "1.02:03:04",
            "12:30",
            "5",
            " 01:00 ",
            "-0:10",
            "1:02:03:04",
        ] {
            assert!(is_time_span(time), "{time}");
        }
        for name in [
            "Opening",
            "24:00",
            "00:60",
            "1:2:3:4:5",
            "",
            "00:00:00.12345678",
            "Chapter 1",
        ] {
            assert!(!is_time_span(name), "{name}");
        }
    }

    #[test]
    fn unnamed_and_time_named_chapters_are_numbered() {
        let settings = ChapterSettings::default();
        let mut chapters = vec![
            named(None),
            named(Some("Opening")),
            named(Some(" ")),
            named(Some("00:10:00.000")),
        ];
        settings.complete(&mut chapters, &video(), Some(0));
        let names: Vec<Option<&str>> = chapters
            .iter()
            .map(|chapter| chapter.name.as_deref())
            .collect();
        assert_eq!(
            names,
            [
                Some("Chapter 1"),
                Some("Opening"),
                Some("Chapter 3"),
                Some("Chapter 4")
            ]
        );
    }

    #[test]
    fn dummy_chapters_fill_videos_without_any() {
        let settings = ChapterSettings {
            dummy_duration_seconds: 300,
            ..ChapterSettings::default()
        };
        let minute = 60 * TICKS_PER_SECOND;
        let mut chapters = Vec::new();
        settings.complete(&mut chapters, &video(), Some(16 * minute));
        let starts: Vec<i64> = chapters
            .iter()
            .map(|chapter| chapter.start_position_ticks / minute)
            .collect();
        assert_eq!(starts, [0, 5, 10], "whole chapters only");
        assert_eq!(chapters[2].name.as_deref(), Some("Chapter 3"));

        let mut audio = Vec::new();
        settings.complete(
            &mut audio,
            &[MediaStream::new(0, MediaStreamType::Audio)],
            Some(16 * minute),
        );
        assert!(audio.is_empty(), "no video stream");
        let mut short = Vec::new();
        settings.complete(&mut short, &video(), Some(5 * minute));
        assert!(short.is_empty(), "not longer than a chapter");
        let mut long = Vec::new();
        settings.complete(&mut long, &video(), Some(13 * 60 * minute));
        assert!(long.is_empty(), "past twelve hours");
        let mut off = Vec::new();
        ChapterSettings::default().complete(&mut off, &video(), Some(16 * minute));
        assert!(off.is_empty(), "off by default");
    }
}
