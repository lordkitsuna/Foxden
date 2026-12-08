//! `ItemHero`: the top of an item's page: its backdrop faded into the
//! page, the poster, name, facts, genres and overview.

use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;
use crate::translations::Translations;

const TICKS_PER_MINUTE: i64 = 600_000_000;

/// The hero of `item`'s page.
#[component]
pub fn ItemHero(item: BaseItemDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let poster = item_image::portrait(&item);
    let backdrop = item_image::backdrop(&item);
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
            {backdrop.map(|image| {
                view! { <CardPicture image=image size=card_picture::BACKDROP loading=Loading::Eager class="backdrop"/> }
            })}
            <div class="hero-body">
                {poster.map(|image| {
                    view! { <CardPicture image=image size=card_picture::HERO_POSTER loading=Loading::Eager class="poster"/> }
                })}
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
