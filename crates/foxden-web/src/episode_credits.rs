//! `EpisodeCredits`: what a series' or season's page gathers from its
//! episodes: the directors and writers credited on them (most episodes
//! first) and the years each season aired. Series rarely carry these
//! credits themselves; their episodes do.

use std::cmp::Reverse;
use std::collections::HashMap;

use foxden_model::JfGuid;
use foxden_model::generated::enums::PersonKind;
use foxden_model::generated::objects::BaseItemDto;

use crate::item_details::NamedLink;

/// The most people of one kind a page lists.
const MAX_PEOPLE: usize = 8;

/// The first and last year a season's episodes aired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YearSpan {
    pub first: i32,
    pub last: i32,
}

impl YearSpan {
    /// "2019", or "2019–2021".
    pub fn label(self) -> String {
        if self.first == self.last {
            self.first.to_string()
        } else {
            format!("{}–{}", self.first, self.last)
        }
    }

    fn include(&mut self, year: i32) {
        self.first = self.first.min(year);
        self.last = self.last.max(year);
    }
}

/// Credits and years gathered from a list of episodes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeCredits {
    pub directors: Vec<NamedLink>,
    pub writers: Vec<NamedLink>,
    /// By season id.
    season_years: HashMap<JfGuid, YearSpan>,
}

/// One person's tally while counting.
struct Tally {
    link: NamedLink,
    episodes: usize,
    first_seen: usize,
}

impl EpisodeCredits {
    /// Gathers from `episodes` (with `People`; `PremiereDate` and
    /// `SeasonId` come with every episode).
    pub fn from_episodes(episodes: &[BaseItemDto]) -> Self {
        let mut directors: HashMap<JfGuid, Tally> = HashMap::new();
        let mut writers: HashMap<JfGuid, Tally> = HashMap::new();
        let mut season_years: HashMap<JfGuid, YearSpan> = HashMap::new();
        for (position, episode) in episodes.iter().enumerate() {
            for person in episode.people.iter().flatten() {
                let tallies = match person.r#type {
                    PersonKind::Director => &mut directors,
                    PersonKind::Writer => &mut writers,
                    _ => continue,
                };
                let tally = tallies.entry(person.id).or_insert_with(|| Tally {
                    link: NamedLink {
                        name: person.name.clone().unwrap_or_default(),
                        href: format!("web/item/{}", person.id),
                    },
                    episodes: 0,
                    first_seen: position,
                });
                tally.episodes += 1;
            }
            let year = episode
                .premiere_date
                .map(|date| chrono::Datelike::year(&date.into_datetime()))
                .or(episode.production_year);
            if let (Some(season), Some(year)) = (episode.season_id, year) {
                season_years
                    .entry(season)
                    .and_modify(|span| span.include(year))
                    .or_insert(YearSpan {
                        first: year,
                        last: year,
                    });
            }
        }
        Self {
            directors: ranked(directors),
            writers: ranked(writers),
            season_years,
        }
    }

    /// The years `season` aired, from its episodes.
    pub fn season_years(&self, season: &JfGuid) -> Option<YearSpan> {
        self.season_years.get(season).copied()
    }
}

/// The people credited on the most episodes first (ties: first seen
/// first), at most `MAX_PEOPLE`.
fn ranked(tallies: HashMap<JfGuid, Tally>) -> Vec<NamedLink> {
    let mut tallies: Vec<Tally> = tallies.into_values().collect();
    tallies.sort_by_key(|tally| (Reverse(tally.episodes), tally.first_seen));
    tallies.truncate(MAX_PEOPLE);
    tallies.into_iter().map(|tally| tally.link).collect()
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use chrono::Utc;
    use foxden_model::JfDateTime;
    use foxden_model::generated::objects::BaseItemPerson;

    use super::*;

    fn guid(digit: char) -> JfGuid {
        digit.to_string().repeat(32).parse().expect("a GUID")
    }

    fn episode(season: char, year: i32, people: &[(char, &str, PersonKind)]) -> BaseItemDto {
        let mut credits = Vec::new();
        for (id, name, kind) in people {
            credits.push(BaseItemPerson {
                id: guid(*id),
                name: Some((*name).to_owned()),
                r#type: *kind,
                ..BaseItemPerson::default()
            });
        }
        BaseItemDto {
            season_id: Some(guid(season)),
            premiere_date: Some(JfDateTime::from_datetime(
                Utc.with_ymd_and_hms(year, 3, 1, 0, 0, 0)
                    .single()
                    .expect("a date"),
            )),
            people: Some(credits),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn credits_rank_by_episodes_and_years_span_seasons() {
        let episodes = [
            episode(
                'a',
                2019,
                &[
                    ('1', "Ann", PersonKind::Director),
                    ('3', "Wes", PersonKind::Writer),
                ],
            ),
            episode(
                'a',
                2020,
                &[
                    ('2', "Bo", PersonKind::Director),
                    ('4', "Al", PersonKind::Actor),
                ],
            ),
            episode('b', 2021, &[('2', "Bo", PersonKind::Director)]),
        ];
        let credits = EpisodeCredits::from_episodes(&episodes);
        let names: Vec<&str> = credits
            .directors
            .iter()
            .map(|link| link.name.as_str())
            .collect();
        assert_eq!(names, ["Bo", "Ann"], "two episodes before one");
        assert_eq!(credits.writers.len(), 1, "actors are not crew");
        assert_eq!(
            credits
                .season_years(&guid('a'))
                .map(YearSpan::label)
                .as_deref(),
            Some("2019–2020")
        );
        assert_eq!(
            credits
                .season_years(&guid('b'))
                .map(YearSpan::label)
                .as_deref(),
            Some("2021")
        );
    }
}
