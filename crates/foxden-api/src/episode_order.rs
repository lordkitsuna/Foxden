//! Which episodes a season shows and in what order: `Series.
//! FilterEpisodesBySeason`, `AiredEpisodeOrderComparer` and the
//! `SortNameComparer` used for specials.

use std::cmp::Ordering;

use foxden_core::Item;
use foxden_core::ordinal_ignore_case;

/// `Episode.AiredSeasonNumber`: the season a special airs in, else its own.
fn aired_season_number(episode: &Item) -> Option<i32> {
    let data = episode.episode.as_ref();
    data.and_then(|data| data.airs_after_season)
        .or_else(|| data.and_then(|data| data.airs_before_season))
        .or(episode.parent_index_number)
}

/// `FilterEpisodesBySeason(episodes, season, includeSpecials)`: the
/// episodes numbered in `season`, specials airing in it when
/// `include_specials` (and it is not the specials season), and the
/// episodes stored in it.
#[must_use]
pub fn season_episodes<'a>(
    episodes: &'a [Item],
    season: &Item,
    include_specials: bool,
) -> Vec<&'a Item> {
    let season_number = season.index_number;
    let specials_in_season = include_specials && season_number.is_some_and(|number| number != 0);
    let virtual_season = season.path.as_deref().is_none_or(str::is_empty);
    episodes
        .iter()
        .filter(|episode| {
            let current = if specials_in_season {
                aired_season_number(episode)
            } else {
                episode.parent_index_number
            };
            match (current, season_number) {
                (Some(current), Some(number)) if current == number => return true,
                (None, None) if virtual_season => return true,
                _ => {}
            }
            episode.links.season_id == Some(season.id)
        })
        .collect()
}

/// Sorts a season's episodes as Jellyfin does: the specials season by
/// sort name, others in aired order. A stable insertion sort, because the
/// aired order is not a total order (Rust's sorts may panic on those).
pub fn sort_season_episodes(episodes: &mut [&Item], season: &Item) {
    if season.index_number.unwrap_or(-1) == 0 {
        insertion_sort(episodes, |left, right| {
            ordinal_ignore_case::fold(&left.names.sort_name)
                .cmp(&ordinal_ignore_case::fold(&right.names.sort_name))
        });
    } else {
        insertion_sort(episodes, aired_order);
    }
}

/// Sorts episodes in aired order (`ItemSortBy.AiredEpisodeOrder`).
pub fn sort_aired(episodes: &mut [&Item]) {
    insertion_sort(episodes, aired_order);
}

fn insertion_sort(items: &mut [&Item], compare: impl Fn(&Item, &Item) -> Ordering) {
    for index in 1..items.len() {
        let mut position = index;
        while position > 0 && compare(items[position - 1], items[position]) == Ordering::Greater {
            items.swap(position - 1, position);
            position -= 1;
        }
    }
}

/// `AiredEpisodeOrderComparer`: episodes by season and number, specials
/// (season 0) placed by their airs-before/after numbers.
#[must_use]
pub fn aired_order(left: &Item, right: &Item) -> Ordering {
    let is_special = |episode: &Item| episode.parent_index_number.unwrap_or(-1) == 0;
    match (is_special(left), is_special(right)) {
        (true, true) => special_value(left).cmp(&special_value(right)),
        (false, false) => compare_episodes(left, right),
        (false, true) => episode_to_special(left, right),
        (true, false) => episode_to_special(right, left).reverse(),
    }
}

/// Where a special sorts among specials: its season, after-season flag,
/// the episode it airs before, then its own number.
fn special_value(special: &Item) -> i64 {
    let data = special.episode.as_ref();
    let airs_after = data.and_then(|data| data.airs_after_season);
    let airs_before = data.and_then(|data| data.airs_before_season);
    let mut value = i64::from(airs_after.or(airs_before).unwrap_or(0)) * 1_000_000_000;
    if airs_after.is_some() {
        value += 1_000_000;
    }
    value += i64::from(data.and_then(|data| data.airs_before_episode).unwrap_or(0)) * 1000;
    value + i64::from(special.index_number.unwrap_or(0))
}

fn compare_episodes(left: &Item, right: &Item) -> Ordering {
    let value = |episode: &Item| {
        i64::from(episode.parent_index_number.unwrap_or(-1)) * 1000
            + i64::from(episode.index_number.unwrap_or(-1))
    };
    let order = value(left).cmp(&value(right));
    match (order, left.dates.premiere_date, right.dates.premiere_date) {
        (Ordering::Equal, Some(left), Some(right)) => left.cmp(&right),
        _ => order,
    }
}

/// An episode against a special: by season, then the special after the
/// season if it airs after it, before the season if it names no episode,
/// else before the episode it airs before.
fn episode_to_special(episode: &Item, special: &Item) -> Ordering {
    let data = special.episode.as_ref();
    let airs_after = data.and_then(|data| data.airs_after_season);
    let special_season = airs_after
        .or_else(|| data.and_then(|data| data.airs_before_season))
        .unwrap_or(-1);
    let episode_season = episode.parent_index_number.unwrap_or(-1);
    if episode_season != special_season {
        return episode_season.cmp(&special_season);
    }
    if airs_after.is_some() {
        return Ordering::Less;
    }
    let Some(before) = data.and_then(|data| data.airs_before_episode) else {
        return Ordering::Greater;
    };
    match episode.index_number {
        None => Ordering::Equal,
        Some(number) if number == before => Ordering::Greater,
        Some(number) => number.cmp(&before),
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::EpisodeData;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_core::PathCase;

    use super::*;

    fn episode(name: &str, season: Option<i32>, number: Option<i32>) -> Item {
        let path = format!("/tv/{name}.mkv");
        let id =
            ItemId::from_key(ItemKind::Episode, &path, "/c", PathCase::Sensitive).expect("episode");
        let mut item = Item::new(id, ItemKind::Episode, name);
        item.path = Some(path);
        item.names.sort_name = name.to_lowercase();
        item.parent_index_number = season;
        item.index_number = number;
        item
    }

    fn special(name: &str, number: i32, airs: EpisodeData) -> Item {
        let mut item = episode(name, Some(0), Some(number));
        item.episode = Some(airs);
        item
    }

    fn names(episodes: &[&Item]) -> Vec<String> {
        episodes
            .iter()
            .map(|item| item.names.name.clone())
            .collect()
    }

    #[test]
    fn specials_air_between_episodes() {
        let season = episode("Season 1", None, Some(1));
        let mut season = season;
        season.kind = ItemKind::Season;
        let episodes = [
            episode("S1E2", Some(1), Some(2)),
            special(
                "Before E2",
                1,
                EpisodeData {
                    airs_before_season: Some(1),
                    airs_before_episode: Some(2),
                    ..EpisodeData::default()
                },
            ),
            episode("S1E1", Some(1), Some(1)),
            special(
                "After S1",
                2,
                EpisodeData {
                    airs_after_season: Some(1),
                    ..EpisodeData::default()
                },
            ),
            special(
                "Before S1",
                3,
                EpisodeData {
                    airs_before_season: Some(1),
                    ..EpisodeData::default()
                },
            ),
            episode("S2E1", Some(2), Some(1)),
        ];
        let mut in_season = season_episodes(&episodes, &season, true);
        sort_season_episodes(&mut in_season, &season);
        assert_eq!(
            names(&in_season),
            ["Before S1", "S1E1", "Before E2", "S1E2", "After S1"]
        );
        let without = season_episodes(&episodes, &season, false);
        assert_eq!(names(&without), ["S1E2", "S1E1"], "no specials");
    }

    #[test]
    fn stored_seasons_and_numbers_both_count() {
        let mut season = episode("Season 1", None, Some(1));
        season.kind = ItemKind::Season;
        let mut stored = episode("Stored", None, None);
        stored.links.season_id = Some(season.id);
        let other = episode("Other", None, None);
        let episodes = [stored, other];
        let found = season_episodes(&episodes, &season, true);
        assert_eq!(names(&found), ["Stored"], "by the stored season");
        let mut specials = episode("Specials", None, Some(0));
        specials.kind = ItemKind::Season;
        let loose = special(
            "Loose special",
            1,
            EpisodeData {
                airs_before_season: Some(1),
                ..EpisodeData::default()
            },
        );
        let found = season_episodes(std::slice::from_ref(&loose), &specials, true);
        assert_eq!(
            names(&found),
            ["Loose special"],
            "the specials season goes by the episode's own season"
        );
    }

    #[test]
    fn the_specials_season_sorts_by_name() {
        let mut specials = episode("Specials", None, Some(0));
        specials.kind = ItemKind::Season;
        let episodes = [
            special("b", 1, EpisodeData::default()),
            special("A", 2, EpisodeData::default()),
            episode("S1E1", Some(1), Some(1)),
        ];
        let mut in_season = season_episodes(&episodes, &specials, true);
        sort_season_episodes(&mut in_season, &specials);
        assert_eq!(names(&in_season), ["A", "b"], "ignoring case");
    }

    #[test]
    fn regular_episodes_by_number_then_premiere() {
        let mut first = episode("x", Some(1), Some(1));
        let mut second = episode("y", Some(1), Some(1));
        first.dates.premiere_date = chrono::DateTime::from_timestamp(200, 0);
        second.dates.premiere_date = chrono::DateTime::from_timestamp(100, 0);
        assert_eq!(aired_order(&first, &second), Ordering::Greater);
        let unnumbered = episode("z", None, None);
        assert_eq!(aired_order(&unnumbered, &first), Ordering::Less, "-1 first");
    }
}
