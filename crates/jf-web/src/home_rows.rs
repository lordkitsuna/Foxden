//! `HomeRows`: Continue Watching, Next Up and each library's latest items,
//! as rows of cards; empty rows are left out.

use leptos::prelude::*;

use crate::home_sections::HomeSections;
use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::WideCard;

/// Where the cards' menus return to.
const HOME: &str = "/web/";

/// The rows below the libraries.
#[component]
pub fn HomeRows(sections: HomeSections) -> impl IntoView {
    let text = expect_context::<Translations>();
    let resume = (!sections.resume.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("HeaderContinueWatching").to_owned()>
                {sections.resume.into_iter().map(|item| view! { <WideCard item=item menu_next=HOME/> }).collect_view()}
            </ItemRow>
        }
    });
    let next_up = (!sections.next_up.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("NextUp").to_owned()>
                {sections.next_up.into_iter().map(|item| view! { <WideCard item=item menu_next=HOME/> }).collect_view()}
            </ItemRow>
        }
    });
    let latest = sections
        .latest
        .into_iter()
        .map(|row| {
            let title = text.format("LatestFromLibrary", &row.library.name.clone().unwrap_or_default());
            view! {
                <ItemRow title=title>
                    {row.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                </ItemRow>
            }
        })
        .collect_view();
    view! { {resume} {next_up} {latest} }
}
