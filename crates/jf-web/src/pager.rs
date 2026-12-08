//! `Pager`: "1-100 of 312" and links to the previous and next pages.

use leptos::prelude::*;

use crate::library_query::LibraryQuery;
use crate::library_query::PAGE_SIZE;
use crate::translations::Translations;

/// The paging line for `total` items.
#[component]
pub fn Pager(query: LibraryQuery, shown: u32, total: u32) -> impl IntoView {
    let text = expect_context::<Translations>();
    let first = if shown == 0 { 0 } else { query.start + 1 };
    let last = query.start + shown;
    let range = text
        .get("ListPaging")
        .replace("{0}", &first.to_string())
        .replace("{1}", &last.to_string())
        .replace("{2}", &total.to_string());
    let previous = (query.start > 0).then(|| {
        let href = query.with_start(query.start.saturating_sub(PAGE_SIZE));
        view! { <a class="button secondary" href=href rel="prev">{text.get("Previous")}</a> }
    });
    let next = (last < total).then(|| {
        let href = query.with_start(last);
        view! { <a class="button secondary" href=href rel="next">{text.get("Next")}</a> }
    });
    view! {
        <nav class="pager">
            <span>{range}</span>
            {previous}
            {next}
        </nav>
    }
}
