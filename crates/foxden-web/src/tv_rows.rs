//! `TvRows`: the TV lists of an item's page: a series' next up and its
//! seasons (with the years they aired), a season's episodes, and the
//! other episodes of an episode's season ("More from Season 1").

use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::episode_credits::EpisodeCredits;
use crate::episode_list::EpisodeList;
use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::CardArt;
use crate::wide_card::WideCard;

/// What `TvRows` shows for one page.
#[derive(Debug, Clone, Default)]
pub struct TvLists {
    /// The page's item: its kind, id and season name.
    pub kind: BaseItemKind,
    pub item_id: JfGuid,
    pub season_name: Option<String>,
    /// A series' next episode.
    pub next_up: Vec<BaseItemDto>,
    /// A series' seasons.
    pub seasons: Vec<BaseItemDto>,
    /// A season's episodes, or the other episodes of an episode's season.
    pub episodes: Vec<BaseItemDto>,
    /// Gathered from a series' or season's episodes.
    pub credits: Option<EpisodeCredits>,
}

/// The rows for `lists`; nothing for other kinds of items.
#[component]
pub fn TvRows(lists: TvLists) -> impl IntoView {
    let text = expect_context::<Translations>();
    let TvLists {
        kind,
        item_id,
        season_name,
        next_up,
        seasons,
        episodes,
        credits,
    } = lists;
    let next_up = (!next_up.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("NextUp").to_owned()>
                {next_up.into_iter().map(|item| view! { <WideCard item=item/> }).collect_view()}
            </ItemRow>
        }
    });
    let seasons = (!seasons.is_empty()).then(|| {
        let cards = seasons
            .into_iter()
            .map(|season| {
                let years = credits
                    .as_ref()
                    .and_then(|credits| credits.season_years(&season.id))
                    .map(|span| span.label());
                view! { <PosterCard item=season subtitle=years/> }
            })
            .collect_view();
        view! {
            <section class="row">
                <h2 class="section-title">{text.get("HeaderSeasons")}</h2>
                <div class="poster-grid seasons">{cards}</div>
            </section>
        }
    });
    let episodes = (!episodes.is_empty()).then(|| match kind {
        BaseItemKind::Season => view! {
            <section class="row">
                <h2 class="section-title">{text.get("Episodes")}</h2>
                <EpisodeList episodes=episodes season_page=format!("/web/item/{item_id}")/>
            </section>
        }
        .into_any(),
        _ => {
            let season = season_name.unwrap_or_default();
            view! {
                <ItemRow title=text.format("MoreFromValue", &season)>
                    {episodes.into_iter().map(|item| view! { <WideCard item=item art=CardArt::Own/> }).collect_view()}
                </ItemRow>
            }
            .into_any()
        }
    });
    view! { {next_up} {seasons} {episodes} }
}
