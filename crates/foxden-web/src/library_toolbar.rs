//! `LibraryToolbar`: a library page's tabs, and its sort, order and
//! status choices as a GET form (no script needed; with the page script
//! a change applies at once), and `AlphabetPicker`, the first-letter
//! links.

use leptos::prelude::*;

use crate::library_query::LibraryQuery;
use crate::library_query::SortOrder;
use crate::library_view;
use crate::library_view::Tab;
use crate::translations::Translations;

/// The tabs and the view form.
#[component]
pub fn LibraryToolbar(tabs: &'static [Tab], query: LibraryQuery) -> impl IntoView {
    let text = expect_context::<Translations>();
    let tab_links = tab_links(tabs, &query, text);
    let sorts = query
        .tab
        .sorts
        .iter()
        .map(|sort| {
            let selected = sort.value == query.sort.value;
            view! { <option value=sort.value selected=selected>{text.get(sort.label_key)}</option> }
        })
        .collect_view();
    let descending = query.order == SortOrder::Descending;
    let status = status_select(&query, text);
    let letter = query.letter.map(|letter| letter.to_string());
    view! {
        {tab_links}
        <form class="view-options" method="get" action=query.page.clone() data-autosubmit=true>
            <input type="hidden" name="tab" value=query.tab.id/>
            {letter.map(|letter| view! { <input type="hidden" name="letter" value=letter/> })}
            {query.genre.clone().map(|genre| view! { <input type="hidden" name="genre" value=genre/> })}
            {query.artist.clone().map(|artist| view! { <input type="hidden" name="artist" value=artist/> })}
            <label class="select">
                <span>{text.get("LabelSortBy")}</span>
                <select name="sort">{sorts}</select>
            </label>
            <label class="select">
                <span>{text.get("LabelSortOrder")}</span>
                <select name="order">
                    <option value="Ascending" selected=!descending>{text.get("Ascending")}</option>
                    <option value="Descending" selected=descending>{text.get("Descending")}</option>
                </select>
            </label>
            {status}
            <button class="button secondary apply" type="submit">{text.get("ButtonOk")}</button>
        </form>
    }
}

/// The tab links (none for a library with one tab).
fn tab_links(
    tabs: &'static [Tab],
    query: &LibraryQuery,
    text: Translations,
) -> impl IntoView + use<> {
    (tabs.len() > 1).then(|| {
        let links = tabs
            .iter()
            .map(|tab| {
                let current = (tab.id == query.tab.id).then_some("page");
                view! { <a class="tab" href=query.tab_href(tab) aria-current=current>{text.get(tab.label_key)}</a> }
            })
            .collect_view();
        view! { <nav class="tabs">{links}</nav> }
    })
}

/// The played-status choice, for tabs that have it.
fn status_select(query: &LibraryQuery, text: Translations) -> impl IntoView + use<> {
    query.tab.has_status_filter.then(|| {
        let options = library_view::STATUS_FILTERS
            .iter()
            .map(|filter| {
                let selected = query.filter.is_some_and(|chosen| chosen.id == filter.id);
                view! { <option value=filter.id selected=selected>{text.get(filter.label_key)}</option> }
            })
            .collect_view();
        view! {
            <label class="select">
                <span>{text.get("LabelStatus")}</span>
                <select name="filter">
                    <option value="">{text.get("All")}</option>
                    {options}
                </select>
            </label>
        }
    })
}

/// Links to the names starting with each letter (`#`: before `A`).
#[component]
pub fn AlphabetPicker(query: LibraryQuery) -> impl IntoView {
    let text = expect_context::<Translations>();
    let base = LibraryQuery {
        letter: None,
        start: 0,
        ..query.clone()
    };
    let all_href = base.with_start(0);
    let all_current = query.letter.is_none().then_some("page");
    let letters = std::iter::once('#')
        .chain('A'..='Z')
        .map(|letter| {
            let target = LibraryQuery {
                letter: Some(letter),
                ..base.clone()
            };
            let current = (query.letter == Some(letter)).then_some("page");
            view! { <a href=target.with_start(0) aria-current=current>{letter.to_string()}</a> }
        })
        .collect_view();
    view! {
        <nav class="alphabet">
            <a href=all_href aria-current=all_current>{text.get("All")}</a>
            {letters}
        </nav>
    }
}
