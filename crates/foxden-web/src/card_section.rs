//! `CardSection`: a titled row of items, posters or wide cards, as the
//! search and favourites pages show them (jellyfin-web's sections).

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::CardArt;
use crate::wide_card::WideCard;

/// A titled group of items.
#[derive(Debug, Clone)]
pub struct CardSection {
    /// The jellyfin-web string naming it.
    pub title: &'static str,
    pub items: Vec<BaseItemDto>,
    /// Wide cards (episodes, videos), else posters.
    pub wide: bool,
}

/// A section as a row of cards.
#[component]
pub fn CardSectionRow(section: CardSection) -> impl IntoView {
    let text = expect_context::<Translations>();
    let wide = section.wide;
    let cards = section
        .items
        .into_iter()
        .map(|item| {
            if wide {
                view! { <WideCard item=item art=CardArt::Own/> }.into_any()
            } else {
                view! { <PosterCard item=item/> }.into_any()
            }
        })
        .collect_view();
    view! { <ItemRow title=text.get(section.title).to_owned()>{cards}</ItemRow> }
}
