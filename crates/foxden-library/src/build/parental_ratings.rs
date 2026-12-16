//! Inherited parental ratings and unrated kinds of scanned items
//! (`BaseItem.OnMetadataChanged`, `GetParentalRatingScore`,
//! `GetBlockUnratedType`), which the browse restrictions filter on.

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::parental_rating;

use crate::build::ScannedItem;

/// Sets each item's inherited parental rating score from its rating, and
/// its unrated kind. The rating is the first custom rating on the item or
/// its display parents (episode → season → series, otherwise the parent
/// folder), else the first official rating there; it is scored in the
/// rating system of `server_country` (the server's `MetadataCountryCode`).
pub fn assign_parental_ratings(items: &mut [ScannedItem], server_country: &str) {
    let index: HashMap<ItemId, usize> = items
        .iter()
        .enumerate()
        .map(|(position, scanned)| (scanned.item.id, position))
        .collect();
    let mut ratings = Vec::with_capacity(items.len());
    for scanned in items.iter() {
        let chain = display_chain(&scanned.item, items, &index);
        ratings.push(inherited_rating(&chain).map(str::to_owned));
    }
    for (scanned, rating) in items.iter_mut().zip(ratings) {
        set_rating_values(&mut scanned.item, rating.as_deref(), server_country);
    }
}

/// `OnMetadataChanged` for one item: its parental rating values from its
/// own ratings and those of `parents`, its display parents nearest first
/// (`display_parent` names each).
pub fn assign_parental_rating(item: &mut Item, parents: &[&Item], server_country: &str) {
    let mut chain = Vec::with_capacity(parents.len() + 1);
    chain.push(&*item);
    chain.extend_from_slice(parents);
    let rating = inherited_rating(&chain).map(str::to_owned);
    set_rating_values(item, rating.as_deref(), server_country);
}

fn set_rating_values(item: &mut Item, rating: Option<&str>, server_country: &str) {
    let score = rating.and_then(|rating| parental_rating::score(rating, None, server_country));
    let ratings = &mut item.ratings;
    ratings.inherited_parental_rating_value = score.map(|score| score.score);
    ratings.inherited_parental_rating_sub_value = score.and_then(|score| score.sub_score);
    ratings.unrated_type = Some(parental_rating::unrated_kind(item.kind).to_owned());
}

/// The custom rating on the display-parent chain, else the official one
/// (`CustomRatingForComparison`, `OfficialRatingForComparison`).
fn inherited_rating<'a>(chain: &[&'a Item]) -> Option<&'a str> {
    let custom = chain
        .iter()
        .find_map(|item| non_empty(item.ratings.custom_rating.as_deref()));
    custom.or_else(|| {
        chain
            .iter()
            .find_map(|item| non_empty(item.ratings.official_rating.as_deref()))
    })
}

/// `item` and its display parents among `items`, nearest first; stops at
/// a parent not scanned or already in the chain.
fn display_chain<'a>(
    item: &'a Item,
    items: &'a [ScannedItem],
    index: &HashMap<ItemId, usize>,
) -> Vec<&'a Item> {
    let mut chain = vec![item];
    let mut current = item;
    while let Some(parent) = display_parent(current)
        .and_then(|id| index.get(&id))
        .map(|&position| &items[position].item)
    {
        if chain.iter().any(|seen| seen.id == parent.id) {
            break;
        }
        chain.push(parent);
        current = parent;
    }
    chain
}

/// Jellyfin's `DisplayParentId`: the season of an episode, the series of
/// a season, else the parent folder.
#[must_use]
pub const fn display_parent(item: &Item) -> Option<ItemId> {
    match item.kind {
        ItemKind::Episode => item.links.season_id,
        ItemKind::Season => item.links.series_id,
        _ => item.links.parent_id,
    }
}

fn non_empty(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use foxden_core::PathCase;

    use super::*;

    fn scanned(kind: ItemKind, path: &str, parent: Option<&Item>) -> ScannedItem {
        let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("has a type");
        let mut item = Item::new(id, kind, path);
        item.links.parent_id = parent.map(|parent| parent.id);
        ScannedItem::new(item, Vec::new())
    }

    /// A series rated TV-MA with a season and two episodes; one episode
    /// rated TV-Y, the series given a custom rating "TV-PG" afterwards.
    fn series() -> Vec<ScannedItem> {
        let mut series = scanned(ItemKind::Series, "/tv/Show", None);
        series.item.ratings.official_rating = Some("TV-MA".to_owned());
        let mut season = scanned(ItemKind::Season, "/tv/Show/Season 1", Some(&series.item));
        season.item.links.series_id = Some(series.item.id);
        let mut episodes = [1, 2].map(|number| {
            let path = format!("/tv/Show/Season 1/E{number}.mkv");
            let mut episode = scanned(ItemKind::Episode, &path, Some(&season.item));
            episode.item.links.series_id = Some(series.item.id);
            episode.item.links.season_id = Some(season.item.id);
            episode
        });
        episodes[1].item.ratings.official_rating = Some("TV-Y".to_owned());
        let [first, second] = episodes;
        vec![series, season, first, second]
    }

    fn score_of(items: &[ScannedItem]) -> Vec<(Option<i32>, Option<i32>)> {
        items
            .iter()
            .map(|scanned| {
                let ratings = &scanned.item.ratings;
                (
                    ratings.inherited_parental_rating_value,
                    ratings.inherited_parental_rating_sub_value,
                )
            })
            .collect()
    }

    #[test]
    fn official_ratings_are_inherited_through_display_parents() {
        let mut items = series();
        assign_parental_ratings(&mut items, "US");
        let ma = (Some(17), Some(1));
        let y = (Some(0), Some(0));
        assert_eq!(score_of(&items), [ma, ma, ma, y]);
        assert_eq!(
            items[3].item.ratings.unrated_type.as_deref(),
            Some("Series")
        );
    }

    #[test]
    fn a_custom_rating_anywhere_up_beats_official_ones() {
        let mut items = series();
        items[0].item.ratings.custom_rating = Some("TV-PG".to_owned());
        assign_parental_ratings(&mut items, "US");
        let pg = (Some(10), Some(0));
        assert_eq!(score_of(&items), [pg, pg, pg, pg]);
    }

    #[test]
    fn an_episode_without_a_season_has_no_display_parent() {
        let mut items = series();
        items[2].item.links.season_id = None;
        items.remove(1);
        assign_parental_ratings(&mut items, "US");
        assert_eq!(score_of(&items)[1], (None, None));
    }

    #[test]
    fn an_episode_inherits_from_its_season_not_its_folder() {
        let mut items = series();
        items[1].item.ratings.custom_rating = Some("TV-PG".to_owned());
        items[2].item.links.parent_id = Some(items[0].item.id);
        let self_id = items[3].item.id;
        items[3].item.links.season_id = Some(self_id);
        assign_parental_ratings(&mut items, "US");
        let pg = (Some(10), Some(0));
        assert_eq!(score_of(&items)[2], pg, "season's custom rating");
        assert_eq!(score_of(&items)[3], (Some(0), Some(0)), "a loop stops");
    }

    #[test]
    fn unrated_and_unknown_ratings_clear_the_score() {
        let mut items = series();
        items[0].item.ratings.official_rating = Some("NR".to_owned());
        items[3].item.ratings.inherited_parental_rating_value = Some(5);
        items[3].item.ratings.official_rating = Some("bogus".to_owned());
        assign_parental_ratings(&mut items, "US");
        assert_eq!(score_of(&items), [(None, None); 4]);
        let movie = scanned(ItemKind::Movie, "/movies/Heat.mkv", None);
        let mut movies = vec![movie];
        assign_parental_ratings(&mut movies, "US");
        assert_eq!(
            movies[0].item.ratings.unrated_type.as_deref(),
            Some("Movie")
        );
    }
}
