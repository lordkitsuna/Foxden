//! `ItemHero`: the top of an item's page: its backdrop faded into the
//! page, the poster, name, facts, genres and overview.

use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::translations::Translations;

const TICKS_PER_MINUTE: i64 = 600_000_000;
const POSTER_WIDTH: u32 = 480;
const BACKDROP_WIDTH: u32 = 1920;

/// The hero of `item`'s page.
#[component]
pub fn ItemHero(item: BaseItemDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let id = item.id.to_string();
    let poster = item
        .image_tags
        .as_ref()
        .and_then(|tags| tags.get("Primary"))
        .map(|tag| {
            format!("Items/{id}/Images/Primary?fillWidth={POSTER_WIDTH}&quality=90&tag={tag}")
        });
    let backdrop = item
        .backdrop_image_tags
        .as_ref()
        .and_then(|tags| tags.first())
        .map(|tag| {
            format!("Items/{id}/Images/Backdrop/0?fillWidth={BACKDROP_WIDTH}&quality=80&tag={tag}")
        });
    let mut facts: Vec<String> = Vec::new();
    facts.extend(item.production_year.map(|year| year.to_string()));
    facts.extend(item.run_time_ticks.map(|ticks| {
        let minutes = (ticks + TICKS_PER_MINUTE - 1) / TICKS_PER_MINUTE;
        text.format("ValueMinutes", &minutes.to_string())
    }));
    facts.extend(item.official_rating.clone());
    facts.extend(item.community_rating.map(|rating| format!("★ {rating:.1}")));
    let genres = item.genres.clone().unwrap_or_default();
    view! {
        <section class="hero">
            {backdrop.map(|src| view! { <img class="backdrop" src=src alt="" decoding="async"/> })}
            <div class="hero-body">
                {poster.map(|src| view! { <img class="poster" src=src alt=""/> })}
                <div>
                    <h1>{item.name.clone().unwrap_or_default()}</h1>
                    <div class="facts-line">
                        {facts.into_iter().map(|fact| view! { <span>{fact}</span> }).collect_view()}
                    </div>
                    <div class="pills">
                        {genres.into_iter().map(|genre| view! { <span class="pill">{genre}</span> }).collect_view()}
                    </div>
                    <p class="overview">{item.overview.unwrap_or_default()}</p>
                </div>
            </div>
        </section>
    }
}
