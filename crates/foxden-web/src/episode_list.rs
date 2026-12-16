//! `EpisodeList`: a season's episodes as jellyfin-web's season page lists
//! them: the still with progress, the number and name, run time and air
//! year, the overview, and a played toggle that returns to the season.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::icon::IconName;
use crate::item_actions::MarkForm;
use crate::item_hero;
use crate::item_image;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;

/// The episodes of the season whose page is `season_page` (its path
/// below `/web/`, where the played toggles return).
#[component]
pub fn EpisodeList(episodes: Vec<BaseItemDto>, season_page: String) -> impl IntoView {
    view! {
        <ol class="episode-list">
            {episodes.into_iter().map(|episode| view! { <EpisodeRow episode=episode season_page=season_page.clone()/> }).collect_view()}
        </ol>
    }
}

#[component]
fn EpisodeRow(episode: BaseItemDto, season_page: String) -> impl IntoView {
    let text = expect_context::<Translations>();
    let href = format!("web/item/{}", episode.id);
    let spoilers = SpoilerProtection::current();
    let image = spoilers.image(
        &episode,
        item_image::own_primary(&episode).or_else(|| item_image::landscape(&episode)),
    );
    let placeholder = image
        .as_ref()
        .and_then(|image| image.placeholder.clone())
        .unwrap_or_default();
    let data = episode.user_data.as_ref();
    let played = data.map(|data| data.played);
    let progress = data
        .and_then(|data| data.played_percentage)
        .filter(|percent| *percent > 0.0 && played != Some(true))
        .map(|percent| view! { <span class="progress"><span style=format!("width:{percent:.1}%")></span></span> });
    let name = item_name::display_name(&episode, ParentInfo::Omit, text);
    let mut facts: Vec<String> = Vec::new();
    facts.extend(episode.run_time_ticks.map(item_hero::display_duration));
    facts.extend(
        episode
            .premiere_date
            .map(|date| chrono::Datelike::year(&date.into_datetime()).to_string()),
    );
    facts.extend(
        episode
            .official_rating
            .clone()
            .filter(|rating| !rating.is_empty()),
    );
    let hides_overview = spoilers.hides(&episode);
    let overview = episode
        .overview
        .clone()
        .filter(|overview| !overview.is_empty())
        .map(|overview| {
            if hides_overview {
                view! {
                    <details class="spoiler">
                        <summary>{text.get("FoxdenShowDescription")}</summary>
                        <p class="episode-overview">{overview}</p>
                    </details>
                }
                .into_any()
            } else {
                view! { <p class="episode-overview">{overview}</p> }.into_any()
            }
        });
    let mark = played.map(|played| {
        let title = if played {
            text.get("Played")
        } else {
            text.get("MarkPlayed")
        };
        view! {
            <MarkForm action=format!("web/item/{}/played", episode.id) on=played title=title icon=IconName::Check next=Some(season_page)/>
        }
    });
    view! {
        <li class="episode">
            <a class="card wide playable" href=href.clone() tabindex="-1" aria-hidden="true">
                <div class="image" style=format!("--aspect:16/9;background-color:{placeholder}")>
                    {image.map(|image| view! { <CardPicture image=image size=card_picture::WIDE loading=Loading::Lazy/> })}
                    {progress}
                </div>
            </a>
            <div class="episode-text">
                <h3><a href=href>{name}</a></h3>
                <div class="facts-line">{facts.into_iter().map(|fact| view! { <span>{fact}</span> }).collect_view()}</div>
                {overview}
            </div>
            {mark}
        </li>
    }
}
