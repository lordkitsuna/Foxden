//! `GapVerdict`: what the "Up next" card says of a gap before the next
//! episode (P23.8o), asked of Denkeeper when the server is connected to
//! it (ADR 0081): episodes it says are missing, not scanned yet or not
//! wanted stop autoplay, named by what they are; episodes not aired yet,
//! or that it does not list, do not. Without an answer the numbers
//! decide, as before.
//!
//! The player island asks (`ask`), at playback start: the page is built
//! without waiting for Denkeeper. The page gives it the question
//! (`GapQuestion`): where to ask, the numbers' warning and the words.

use serde::Deserialize;
use serde::Serialize;

use crate::browser_api::BrowserApi;

/// One episode Denkeeper lists in the gap (`/foxden/Denkeeper/Episodes`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GapEpisode {
    pub season_number: i32,
    pub episode_number: i32,
    pub status: GapStatus,
    pub denkeeper_id: i64,
}

/// What Denkeeper says of an episode in the gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum GapStatus {
    /// Not in the library, and wanted: Denkeeper can search for it.
    Missing,
    /// Its file is there but not scanned yet.
    NotScanned,
    /// Skipped on purpose.
    NotWanted,
    /// Not aired yet: playback goes on.
    NotAired,
    /// A status this client does not know: playback goes on.
    #[serde(other)]
    Unknown,
}

/// `/foxden/Denkeeper/Episodes`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GapAnswer {
    episodes: Vec<GapEpisode>,
    /// Whether the caller may ask Denkeeper to search (administrators).
    can_search: bool,
}

/// The warnings by what Denkeeper says, in the page's language, each
/// with `{0}` for the episodes (`S1:E5-6, S1:E9`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GapWords {
    /// "Not in the library: {0}".
    pub missing: String,
    /// "Not scanned yet: {0}".
    pub not_scanned: String,
    /// "Not wanted: {0}".
    pub not_wanted: String,
}

/// What the player asks Denkeeper about a gap the numbers show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GapQuestion {
    /// `foxden/Denkeeper/Episodes?episodeId=&season=&first=&last=`,
    /// relative to `<base href>`.
    pub path: String,
    /// The path asks about part of the gap (the first of several missing
    /// seasons): when nothing listed stops autoplay, the numbers' warning
    /// stands.
    #[serde(default)]
    pub partial: bool,
    /// The numbers' warning: shown until Denkeeper answers, and when it
    /// cannot (no connection, a series it does not have, a failure).
    pub numbers_warning: String,
    /// The warnings for Denkeeper's answers.
    pub words: GapWords,
}

/// The gap's warning, by what Denkeeper says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapVerdict {
    pub warning: String,
    /// Denkeeper's ids of the missing episodes, for the caller to search
    /// for; empty when there are none or the caller may not search.
    pub search_ids: Vec<i64>,
}

/// The statuses that stop autoplay, in this order: the first found
/// names the warning.
const STOPPING: [GapStatus; 3] = [
    GapStatus::Missing,
    GapStatus::NotScanned,
    GapStatus::NotWanted,
];

impl GapVerdict {
    /// The verdict on the gap `question` names: Denkeeper's when it
    /// answers (`None`: nothing in the gap stops autoplay), else the
    /// numbers'.
    pub async fn ask(api: &BrowserApi, question: &GapQuestion) -> Option<Self> {
        match api.get_json::<GapAnswer>(&question.path).await {
            Ok(answer) => {
                let Some(mut verdict) = Self::from_listed(&answer.episodes, &question.words) else {
                    return question.partial.then(|| Self::from_numbers(question));
                };
                if !answer.can_search {
                    verdict.search_ids.clear();
                }
                Some(verdict)
            }
            Err(_) => Some(Self::from_numbers(question)),
        }
    }

    /// The numbers' verdict: their warning, nothing to search for.
    pub fn from_numbers(question: &GapQuestion) -> Self {
        Self {
            warning: question.numbers_warning.clone(),
            search_ids: Vec::new(),
        }
    }

    /// The verdict on the episodes Denkeeper listed; none when nothing
    /// in them stops autoplay.
    pub fn from_listed(listed: &[GapEpisode], words: &GapWords) -> Option<Self> {
        for status in STOPPING {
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
                if episode.status == GapStatus::Missing {
                    search_ids.push(episode.denkeeper_id);
                }
            }
            let template = match status {
                GapStatus::Missing => &words.missing,
                GapStatus::NotScanned => &words.not_scanned,
                GapStatus::NotWanted => &words.not_wanted,
                GapStatus::NotAired | GapStatus::Unknown => continue,
            };
            return Some(Self {
                warning: template.replace("{0}", &ranges(numbers)),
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

    fn listed(number: i32, status: GapStatus) -> GapEpisode {
        GapEpisode {
            season_number: 1,
            episode_number: number,
            status,
            denkeeper_id: i64::from(number) * 10,
        }
    }

    fn words() -> GapWords {
        GapWords {
            missing: "Not in the library: {0}".to_owned(),
            not_scanned: "Not scanned yet: {0}".to_owned(),
            not_wanted: "Not wanted: {0}".to_owned(),
        }
    }

    #[test]
    fn the_first_stopping_status_names_the_warning() {
        let words = words();
        let verdict = GapVerdict::from_listed(
            &[
                listed(5, GapStatus::Missing),
                listed(6, GapStatus::Missing),
                listed(7, GapStatus::NotWanted),
                listed(9, GapStatus::Missing),
            ],
            &words,
        )
        .expect("missing episodes stop");
        assert_eq!(verdict.warning, "Not in the library: S1:E5-6, S1:E9");
        assert_eq!(verdict.search_ids, [50, 60, 90]);
        let scanned = GapVerdict::from_listed(
            &[
                listed(5, GapStatus::NotScanned),
                listed(6, GapStatus::NotWanted),
            ],
            &words,
        )
        .expect("a file not scanned yet stops");
        assert_eq!(scanned.warning, "Not scanned yet: S1:E5");
        assert!(scanned.search_ids.is_empty(), "nothing to search for");
        let skipped =
            GapVerdict::from_listed(&[listed(5, GapStatus::NotWanted)], &words).expect("stops");
        assert_eq!(skipped.warning, "Not wanted: S1:E5");
    }

    #[test]
    fn unaired_and_unlisted_episodes_play_on() {
        let words = words();
        assert_eq!(
            GapVerdict::from_listed(&[listed(5, GapStatus::NotAired)], &words),
            None
        );
        assert_eq!(
            GapVerdict::from_listed(&[], &words),
            None,
            "a numbering quirk"
        );
    }

    #[test]
    fn a_status_this_client_does_not_know_plays_on() {
        let episode: GapEpisode = serde_json::from_str(
            r#"{"SeasonNumber":1,"EpisodeNumber":5,"Status":"Later","DenkeeperId":50}"#,
        )
        .expect("an episode");
        assert_eq!(episode.status, GapStatus::Unknown);
        assert_eq!(GapVerdict::from_listed(&[episode], &words()), None);
    }
}
