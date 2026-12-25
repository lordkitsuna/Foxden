//! `DenkeeperEpisode` and `DenkeeperSeries`: what Denkeeper's
//! `/api/v5/episode` and `/api/v5/series` say (ADR 0081), and the
//! status of an episode the library lacks.

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

/// One episode as Denkeeper lists it. Fields it does not know are left
/// out of its answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DenkeeperEpisode {
    pub id: i64,
    pub series_id: i64,
    pub season_number: i32,
    pub episode_number: i32,
    #[serde(default)]
    pub air_date_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    pub has_file: bool,
    #[serde(default)]
    pub monitored: bool,
}

/// What an episode the library lacks is, by Denkeeper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EpisodeStatus {
    /// Aired and wanted, without a file: a search may find it.
    Missing,
    /// Aired, and the user chose not to get it.
    NotWanted,
    /// Denkeeper has its file; the library's scan has not reached it.
    NotScanned,
    /// Not aired yet, or its air date is unknown.
    NotAired,
}

impl DenkeeperEpisode {
    /// Its status at `now`, for an episode the library lacks.
    #[must_use]
    pub fn status(&self, now: DateTime<Utc>) -> EpisodeStatus {
        if self.has_file {
            return EpisodeStatus::NotScanned;
        }
        match self.air_date_utc {
            Some(aired) if aired <= now => {
                if self.monitored {
                    EpisodeStatus::Missing
                } else {
                    EpisodeStatus::NotWanted
                }
            }
            _ => EpisodeStatus::NotAired,
        }
    }
}

/// One series as Denkeeper lists it, with the ids it can be matched by.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DenkeeperSeries {
    pub id: i64,
    #[serde(default)]
    pub tvdb_id: Option<i64>,
    #[serde(default)]
    pub tmdb_id: Option<i64>,
    #[serde(default)]
    pub imdb_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_follow_file_air_date_and_monitoring() {
        let sample = r#"{"id":412,"seriesId":7,"tvdbId":0,"episodeFileId":0,"seasonNumber":1,
            "episodeNumber":5,"title":"Five","airDate":"2025-02-03","airDateUtc":"2025-02-03T02:00:00Z",
            "runtime":24,"hasFile":false,"monitored":true,"unverifiedSceneNumbering":false}"#;
        let episode: DenkeeperEpisode = serde_json::from_str(sample).expect("Denkeeper's sample");
        let now: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().expect("a time");
        assert_eq!(episode.status(now), EpisodeStatus::Missing);
        let not_wanted = DenkeeperEpisode {
            monitored: false,
            ..episode
        };
        assert_eq!(not_wanted.status(now), EpisodeStatus::NotWanted);
        let downloaded = DenkeeperEpisode {
            has_file: true,
            ..episode
        };
        assert_eq!(downloaded.status(now), EpisodeStatus::NotScanned);
        let before: DateTime<Utc> = "2025-02-01T00:00:00Z".parse().expect("a time");
        assert_eq!(episode.status(before), EpisodeStatus::NotAired);
        let unknown: DenkeeperEpisode = serde_json::from_str(
            r#"{"id":1,"seriesId":7,"seasonNumber":2,"episodeNumber":1,"hasFile":false,"monitored":true}"#,
        )
        .expect("no air date");
        assert_eq!(
            unknown.status(now),
            EpisodeStatus::NotAired,
            "unknown air date"
        );
    }
}
