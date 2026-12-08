//! `PageHeader`: the bar on top of every signed-in page.

use leptos::prelude::*;

use crate::web_router::BASE_PATH;

/// The bar on top: home link and sign-out.
#[component]
pub fn PageHeader() -> impl IntoView {
    view! {
        <header>
            <a class="home" href=format!("{BASE_PATH}/")>"Jellyfin RS"</a>
            <form method="post" action=format!("{BASE_PATH}/logout")>
                <button type="submit">"Sign out"</button>
            </form>
        </header>
    }
}
