//! `EpisodeGap`: what seems to be missing between the episode playing and
//! the one the player would play next (P23.8o; our own, Jellyfin goes on
//! silently). Only numbered episodes of numbered seasons are checked, so
//! specials and unnumbered episodes never warn; the next season is only
//! checked for its first episode, as a season's length is not known.
//! With a Denkeeper connection, `GapVerdict` asks it what the gap is
//! (ADR 0081).

use foxden_model::generated::objects::BaseItemDto;

use crate::translations::Translations;

/// Episodes or a season not in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeGap {
    /// Episodes `first` to `last` of `season`.
    Episodes { season: i32, first: i32, last: i32 },
    /// Whole seasons `first` to `last` between the two.
    Seasons { first: i32, last: i32 },
}

impl EpisodeGap {
    /// The gap between `current` and `next`, if any.
    pub fn between(current: &BaseItemDto, next: &BaseItemDto) -> Option<Self> {
        let season = current.parent_index_number.filter(|season| *season > 0)?;
        let last = current.index_number_end.or(current.index_number)?;
        let next_season = next.parent_index_number.filter(|season| *season > 0)?;
        let next_first = next.index_number?;
        if next_season == season {
            return (next_first > last + 1).then_some(Self::Episodes {
                season,
                first: last + 1,
                last: next_first - 1,
            });
        }
        if next_season > season + 1 {
            return Some(Self::Seasons {
                first: season + 1,
                last: next_season - 1,
            });
        }
        (next_season == season + 1 && next_first > 1).then_some(Self::Episodes {
            season: next_season,
            first: 1,
            last: next_first - 1,
        })
    }

    /// The warning the "Up next" card shows.
    pub fn warning(self, text: Translations) -> String {
        let missing = match self {
            Self::Episodes {
                season,
                first,
                last,
            } if first == last => format!("S{season}:E{first}"),
            Self::Episodes {
                season,
                first,
                last,
            } => format!("S{season}:E{first}-{last}"),
            Self::Seasons { first, last } if first == last => {
                text.format("FoxdenSeasonNumber", &first.to_string())
            }
            Self::Seasons { first, last } => {
                text.format("FoxdenSeasonNumbers", &format!("{first}-{last}"))
            }
        };
        text.format("FoxdenMissingEpisodes", &missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(season: Option<i32>, number: Option<i32>, end: Option<i32>) -> BaseItemDto {
        BaseItemDto {
            parent_index_number: season,
            index_number: number,
            index_number_end: end,
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn gaps_within_and_across_seasons() {
        let at = |season, number| episode(Some(season), Some(number), None);
        assert_eq!(EpisodeGap::between(&at(1, 4), &at(1, 5)), None);
        assert_eq!(
            EpisodeGap::between(&at(1, 4), &at(1, 6)),
            Some(EpisodeGap::Episodes {
                season: 1,
                first: 5,
                last: 5
            })
        );
        let double = episode(Some(1), Some(4), Some(5));
        assert_eq!(EpisodeGap::between(&double, &at(1, 6)), None, "4-5 then 6");
        assert_eq!(EpisodeGap::between(&at(1, 4), &at(1, 4)), None, "a version");
        assert_eq!(EpisodeGap::between(&at(1, 12), &at(2, 1)), None);
        assert_eq!(
            EpisodeGap::between(&at(1, 12), &at(2, 3)),
            Some(EpisodeGap::Episodes {
                season: 2,
                first: 1,
                last: 2
            })
        );
        assert_eq!(
            EpisodeGap::between(&at(1, 12), &at(3, 1)),
            Some(EpisodeGap::Seasons { first: 2, last: 2 })
        );
        assert_eq!(
            EpisodeGap::between(&at(1, 12), &at(4, 1)),
            Some(EpisodeGap::Seasons { first: 2, last: 3 }),
            "every season between"
        );
        assert_eq!(EpisodeGap::between(&at(1, 3), &at(0, 1)), None, "a special");
        assert_eq!(EpisodeGap::between(&at(0, 1), &at(1, 3)), None);
        let unnumbered = episode(Some(1), None, None);
        assert_eq!(EpisodeGap::between(&at(1, 3), &unnumbered), None);
        assert_eq!(EpisodeGap::between(&unnumbered, &at(1, 9)), None);
        assert_eq!(
            EpisodeGap::between(&episode(None, Some(1), None), &at(1, 3)),
            None
        );
    }

    #[test]
    fn warnings_name_what_is_missing() {
        let text = Translations::choose(None, None);
        let one = EpisodeGap::Episodes {
            season: 1,
            first: 5,
            last: 5,
        };
        assert_eq!(one.warning(text), "Not in the library: S1:E5");
        let some = EpisodeGap::Episodes {
            season: 2,
            first: 1,
            last: 3,
        };
        assert_eq!(some.warning(text), "Not in the library: S2:E1-3");
        assert_eq!(
            EpisodeGap::Seasons { first: 2, last: 2 }.warning(text),
            "Not in the library: Season 2"
        );
        assert_eq!(
            EpisodeGap::Seasons { first: 2, last: 3 }.warning(text),
            "Not in the library: Seasons 2-3"
        );
    }
}
