//! `ItemRow`: a titled, horizontally scrolling row of cards (the home
//! page's sections).

use leptos::prelude::*;

/// A row titled `title` holding `children` (cards).
#[component]
pub fn ItemRow(title: String, children: Children) -> impl IntoView {
    view! {
        <section class="row">
            <h2 class="section-title">{title}</h2>
            <div class="scroller">{children()}</div>
        </section>
    }
}
