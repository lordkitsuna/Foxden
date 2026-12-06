//! `ResumeSettings`: when a reported playback position is kept, dropped or
//! counts as played to the end (`UserDataManager.UpdatePlayState`).

use crate::Item;
use crate::ItemKind;
use crate::UserItemData;

/// Ticks in a second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// Ticks in a minute.
const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;

/// The server's resume thresholds (`ServerConfiguration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumeSettings {
    /// Below this share of the runtime, in percent, nothing is kept.
    pub min_resume_pct: i32,
    /// Above this share, in percent, the item is played.
    pub max_resume_pct: i32,
    /// Items shorter than this are played once a position is kept.
    pub min_resume_duration_seconds: i32,
    /// Audio books: minutes in below which nothing is kept.
    pub min_audiobook_resume: i32,
    /// Audio books: minutes left below which the book is played.
    pub max_audiobook_resume: i32,
}

impl ResumeSettings {
    /// Stores `position` (ticks) in `data` as `UpdatePlayState` does and
    /// returns whether the item was played to the end. A negative
    /// position is kept as 0 (Jellyfin stores it as sent).
    #[must_use]
    pub fn update_play_state(self, item: &Item, data: &mut UserItemData, position: i64) -> bool {
        let runtime = item.run_time_ticks.unwrap_or(0);
        let mut position = position.max(0);
        let mut completed = false;
        if runtime <= 0 {
            completed = true;
            position = 0;
        } else if position > 0 && item.kind == ItemKind::AudioBook {
            if position < i64::from(self.min_audiobook_resume) * TICKS_PER_MINUTE {
                position = 0;
            } else if runtime - position < i64::from(self.max_audiobook_resume) * TICKS_PER_MINUTE
                || position >= runtime
            {
                position = 0;
                completed = true;
            }
        } else if position > 0 && item.kind != ItemKind::Book {
            let percent_times_runtime = i128::from(position) * 100;
            if percent_times_runtime < i128::from(self.min_resume_pct) * i128::from(runtime) {
                position = 0;
            } else if percent_times_runtime > i128::from(self.max_resume_pct) * i128::from(runtime)
                || position >= runtime - TICKS_PER_SECOND
                || runtime < i64::from(self.min_resume_duration_seconds) * TICKS_PER_SECOND
            {
                position = 0;
                completed = true;
            }
        }
        if completed {
            data.played = true;
        }
        if !item.supports_played_status() {
            position = 0;
            data.played = false;
        }
        if !item.supports_position_resume() {
            position = 0;
        }
        data.playback_position_ticks = position;
        completed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemId;

    const SETTINGS: ResumeSettings = ResumeSettings {
        min_resume_pct: 5,
        max_resume_pct: 90,
        min_resume_duration_seconds: 300,
        min_audiobook_resume: 5,
        max_audiobook_resume: 5,
    };

    /// An item of `kind` running `minutes`.
    fn item(kind: ItemKind, minutes: i64) -> Item {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::nil()), kind, "x");
        item.run_time_ticks = Some(minutes * TICKS_PER_MINUTE);
        item
    }

    /// The stored position (in minutes), played flag and the result.
    fn update(item: &Item, minutes: f64) -> (f64, bool, bool) {
        let mut data = UserItemData::new("key".to_owned());
        #[expect(clippy::cast_possible_truncation, reason = "test values")]
        let ticks = (minutes * 600_000_000.0) as i64;
        let completed = SETTINGS.update_play_state(item, &mut data, ticks);
        #[expect(clippy::cast_precision_loss, reason = "test values")]
        let stored = data.playback_position_ticks as f64 / 600_000_000.0;
        (stored, data.played, completed)
    }

    #[test]
    fn videos_keep_positions_between_the_thresholds() {
        let movie = item(ItemKind::Movie, 100);
        assert_eq!(update(&movie, 4.9), (0.0, false, false), "under 5%");
        assert_eq!(update(&movie, 5.0), (5.0, false, false), "5% is kept");
        assert_eq!(update(&movie, 90.0), (90.0, false, false), "90% is kept");
        assert_eq!(update(&movie, 90.1), (0.0, true, true), "over 90%");
        assert_eq!(update(&movie, 0.0), (0.0, false, false), "no position");
        let all_the_way = ResumeSettings {
            max_resume_pct: 100,
            ..SETTINGS
        };
        let mut data = UserItemData::new("key".to_owned());
        let runtime = 100 * TICKS_PER_MINUTE;
        assert!(
            all_the_way.update_play_state(&movie, &mut data, runtime - TICKS_PER_SECOND),
            "a second left"
        );
        assert!(
            !all_the_way.update_play_state(&movie, &mut data, runtime - TICKS_PER_SECOND - 1),
            "just over a second left"
        );
        let short = item(ItemKind::Video, 4);
        assert_eq!(
            update(&short, 2.0),
            (0.0, true, true),
            "under 5 minutes long"
        );
        let mut sample = item(ItemKind::Video, 100);
        sample.extra_type = Some(crate::ExtraType::Sample);
        assert_eq!(update(&sample, 50.0), (0.0, false, false), "no resume");
    }

    #[test]
    fn unknown_runtimes_and_other_kinds() {
        let mut movie = item(ItemKind::Movie, 0);
        movie.run_time_ticks = None;
        assert_eq!(
            update(&movie, 10.0),
            (0.0, true, true),
            "no runtime: played"
        );
        let song = item(ItemKind::Audio, 100);
        assert_eq!(
            update(&song, 50.0),
            (0.0, false, false),
            "songs keep no position"
        );
        let photo = item(ItemKind::Photo, 0);
        assert_eq!(update(&photo, 1.0), (0.0, false, true), "never played");
        let book = item(ItemKind::Book, 100);
        assert_eq!(update(&book, 99.0), (99.0, false, false), "no thresholds");
        assert_eq!(
            update(&item(ItemKind::Movie, 100), -3.0),
            (0.0, false, false)
        );
    }

    #[test]
    fn audio_books_use_minutes() {
        let book = item(ItemKind::AudioBook, 600);
        assert_eq!(
            update(&book, 4.9),
            (0.0, false, false),
            "under 5 minutes in"
        );
        assert_eq!(update(&book, 5.0), (5.0, false, false));
        assert_eq!(
            update(&book, 595.0),
            (595.0, false, false),
            "5 minutes left"
        );
        assert_eq!(update(&book, 595.1), (0.0, true, true), "under 5 left");
        let no_margin = ResumeSettings {
            max_audiobook_resume: 0,
            ..SETTINGS
        };
        let mut data = UserItemData::new("key".to_owned());
        assert!(
            no_margin.update_play_state(&book, &mut data, 600 * TICKS_PER_MINUTE),
            "the end itself"
        );
        let short = item(ItemKind::AudioBook, 4);
        assert_eq!(update(&short, 4.0), (0.0, false, false), "the minimum wins");
    }
}
