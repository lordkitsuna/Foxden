//! `PageHeader`: the bar on top of every signed-in page.

use leptos::prelude::*;

/// The bar on top: home link and sign-out.
#[component]
pub fn PageHeader() -> impl IntoView {
    view! {
        <header>
            <a class="home" href="web/">"Jellyfin RS"</a>
            <form method="post" action="web/logout">
                <button type="submit">"Sign out"</button>
            </form>
        </header>
    }
}
