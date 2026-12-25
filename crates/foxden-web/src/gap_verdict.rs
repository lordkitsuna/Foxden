//! `GapVerdict`: what the "Up next" card says of a gap before the next
//! episode (P23.8o), asked of Denkeeper when the server is connected to
//! it (ADR 0081): episodes it says are missing, not scanned yet or not
//! wanted stop autoplay, named by what they are; episodes not aired yet,
//! or that it does not list, do not. Without an answer the numbers
//! decide, as before.

use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::caller::Caller;
use crate::episode_gap::EpisodeGap;
use crate::translations::Translations;

/// One episode Denkeeper lists in the gap (`/foxden/Denkeeper/Episodes`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GapEpisode {
    pub season_number: i32,
    pub episode_number: i32,
    /// `Missing`, `NotWanted`, `NotScanned` or `NotAired`.
    pub status: String,
    pub denkeeper_id: i64,
}

/// `/foxden/Denkeeper/Episodes`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GapAnswer {
    episodes: Vec<GapEpisode>,
    /// Whether the caller may ask Denkeeper to search (administrators).
    can_search: bool,
}

/// The gap's warning, by what Denkeeper says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapVerdict {
    pub warning: String,
    /// Denkeeper's ids of the missing episodes, for the caller to search
    /// for; empty when there are none or the caller may not search.
    pub search_ids: Vec<i64>,
}

/// The statuses that stop autoplay, the first found naming the warning.
const STOPPING: [(&str, &str); 3] = [
    ("Missing", "FoxdenMissingEpisodes"),
    ("NotScanned", "FoxdenEpisodesNotScanned"),
    ("NotWanted", "FoxdenEpisodesNotWanted"),
];

impl GapVerdict {
    /// The verdict on `gap` before the episode after `episode_id`:
    /// Denkeeper's when it answers, else the numbers'.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        episode_id: &str,
        gap: EpisodeGap,
        text: Translations,
    ) -> Option<Self> {
        let path = match gap {
            EpisodeGap::Episodes {
                season,
                first,
                last,
            } => format!(
                "/foxden/Denkeeper/Episodes?episodeId={episode_id}&season={season}&first={first}&last={last}"
            ),
            EpisodeGap::Season(season) => {
                format!("/foxden/Denkeeper/Episodes?episodeId={episode_id}&season={season}")
            }
        };
        match api.get::<GapAnswer>(caller, &path).await {
            Ok(answer) => {
                let mut verdict = Self::from_listed(&answer.episodes, text)?;
                if !answer.can_search {
                    verdict.search_ids.clear();
                }
                Some(verdict)
            }
            Err(_) => Some(Self {
                warning: gap.warning(text),
                search_ids: Vec::new(),
            }),
        }
    }

    /// The verdict on the episodes Denkeeper listed; none when nothing
    /// in them stops autoplay.
    pub fn from_listed(listed: &[GapEpisode], text: Translations) -> Option<Self> {
        for (status, key) in STOPPING {
            let mut numbers: Vec<(i32, i32)> = Vec::new();
            for episode in listed {
                if episode.status == status {
                    numbers.push((episode.season_number, episode.episode_number));
                }
            }
            if numbers.is_empty() {
                continue;
            }
            let mut search_ids = Vec::new();
            for episode in listed {
                if episode.status == "Missing" {
                    search_ids.push(episode.denkeeper_id);
                }
            }
            return Some(Self {
                warning: text.format(key, &ranges(numbers)),
                search_ids,
            });
        }
        None
    }
}

/// Episode numbers as runs: `S1:E5-6, S1:E9`.
fn ranges(mut numbers: Vec<(i32, i32)>) -> String {
    numbers.sort_unstable();
    numbers.dedup();
    // (season, first, last) of each run.
    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    for (season, number) in numbers {
        match runs.last_mut() {
            Some(run) if run.0 == season && run.2 + 1 == number => run.2 = number,
            _ => runs.push((season, number, number)),
        }
    }
    let mut named: Vec<String> = Vec::new();
    for (season, first, last) in runs {
        named.push(if first == last {
            format!("S{season}:E{first}")
        } else {
            format!("S{season}:E{first}-{last}")
        });
    }
    named.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(number: i32, status: &str) -> GapEpisode {
        GapEpisode {
            season_number: 1,
            episode_number: number,
            status: status.to_owned(),
            denkeeper_id: i64::from(number) * 10,
        }
    }

    #[test]
    fn the_first_stopping_status_names_the_warning() {
        let text = Translations::choose(None, None);
        let verdict = GapVerdict::from_listed(
            &[
                listed(5, "Missing"),
                listed(6, "Missing"),
                listed(7, "NotWanted"),
                listed(9, "Missing"),
            ],
            text,
        )
        .expect("missing episodes stop");
        assert_eq!(verdict.warning, "Not in the library: S1:E5-6, S1:E9");
        assert_eq!(verdict.search_ids, [50, 60, 90]);
        let scanned =
            GapVerdict::from_listed(&[listed(5, "NotScanned"), listed(6, "NotWanted")], text)
                .expect("a file not scanned yet stops");
        assert_eq!(scanned.warning, "Not scanned yet: S1:E5");
        assert!(scanned.search_ids.is_empty(), "nothing to search for");
        let skipped = GapVerdict::from_listed(&[listed(5, "NotWanted")], text).expect("stops");
        assert_eq!(skipped.warning, "Not wanted: S1:E5");
    }

    #[test]
    fn unaired_and_unlisted_episodes_play_on() {
        let text = Translations::choose(None, None);
        assert_eq!(
            GapVerdict::from_listed(&[listed(5, "NotAired")], text),
            None
        );
        assert_eq!(
            GapVerdict::from_listed(&[], text),
            None,
            "a numbering quirk"
        );
    }
}
