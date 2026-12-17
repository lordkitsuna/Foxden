//! `HomeRows`: the home page's sections in the user's order
//! (`HomeLayout`): the libraries as tiles or buttons, Continue Watching
//! (merged with Next Up when the user asks, at the first of the two),
//! Continue Listening and Reading, Next Up, and each library's latest
//! items. Empty rows are left out; Live TV and active recordings are not
//! shown yet.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::home_layout::HomeSection;
use crate::home_sections::HomeSections;
use crate::item_row::ItemRow;
use crate::library_tile::LibraryTile;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::CardArt;
use crate::wide_card::WideCard;

/// Where the cards' menus return to.
const HOME: &str = "/web/";

/// The sections.
#[component]
pub fn HomeRows(sections: HomeSections, views: Vec<BaseItemDto>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let merged = sections.layout.merged_resume
        && sections.layout.shows(HomeSection::Resume)
        && sections.layout.shows(HomeSection::NextUp);
    let mut merged_shown = false;
    // jellyfin-web's "episode images" setting: an episode's own still
    // instead of its series' picture.
    let art = if sections.episode_images {
        CardArt::Own
    } else {
        CardArt::Inherited
    };
    let mut rows = Vec::new();
    for section in sections.layout.sections.clone() {
        let row = match section {
            HomeSection::SmallLibraryTiles => library_tiles(&views, text).into_any(),
            HomeSection::LibraryButtons => library_buttons(&views, text).into_any(),
            HomeSection::Resume | HomeSection::NextUp if merged => {
                if merged_shown {
                    continue;
                }
                merged_shown = true;
                wide_row(
                    text.get("HeaderContinueWatching"),
                    sections.merged_resume(),
                    art,
                )
                .into_any()
            }
            HomeSection::Resume => wide_row(
                text.get("HeaderContinueWatching"),
                sections.resume.clone(),
                art,
            )
            .into_any(),
            HomeSection::NextUp => {
                wide_row(text.get("NextUp"), sections.next_up.clone(), art).into_any()
            }
            HomeSection::ResumeAudio => poster_row(
                text.get("HeaderContinueListening").to_owned(),
                sections.resume_audio.clone(),
            )
            .into_any(),
            HomeSection::ResumeBook => poster_row(
                text.get("HeaderContinueReading").to_owned(),
                sections.resume_book.clone(),
            )
            .into_any(),
            HomeSection::LatestMedia => latest_rows(&sections, text).into_any(),
            HomeSection::ActiveRecordings | HomeSection::LiveTv | HomeSection::None => continue,
        };
        rows.push(row);
    }
    rows.collect_view()
}

/// "My Media" as tiles.
fn library_tiles(views: &[BaseItemDto], text: Translations) -> impl IntoView + use<> {
    let views = views.to_vec();
    view! {
        <section class="row">
            <h2 class="section-title">{text.get("HeaderMyMedia")}</h2>
            <div class="scroller tiles">
                {views.into_iter().map(|view| view! { <LibraryTile view=view/> }).collect_view()}
            </div>
        </section>
    }
}

/// "My Media (small)": the libraries as buttons.
fn library_buttons(views: &[BaseItemDto], text: Translations) -> impl IntoView + use<> {
    let links: Vec<(String, String)> = views
        .iter()
        .map(|view| {
            (
                format!("web/library/{}", view.id),
                view.name.clone().unwrap_or_default(),
            )
        })
        .collect();
    view! {
        <section class="row">
            <h2 class="section-title">{text.get("HeaderMyMedia")}</h2>
            <div class="library-buttons">
                {links.into_iter().map(|(href, name)| view! { <a class="button secondary" href=href>{name}</a> }).collect_view()}
            </div>
        </section>
    }
}

/// A row of wide cards with their menus, unless empty.
fn wide_row(title: &str, items: Vec<BaseItemDto>, art: CardArt) -> Option<impl IntoView + use<>> {
    let title = title.to_owned();
    (!items.is_empty()).then(|| {
        view! {
            <ItemRow title=title>
                {items.into_iter().map(|item| view! { <WideCard item=item art=art menu_next=HOME/> }).collect_view()}
            </ItemRow>
        }
    })
}

/// A row of posters, unless empty.
fn poster_row(title: String, items: Vec<BaseItemDto>) -> Option<impl IntoView + use<>> {
    (!items.is_empty()).then(|| {
        view! {
            <ItemRow title=title>
                {items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
            </ItemRow>
        }
    })
}

/// Each library's latest items.
fn latest_rows(sections: &HomeSections, text: Translations) -> impl IntoView + use<> {
    let rows = sections.latest.clone();
    rows.into_iter()
        .map(|row| {
            let title = text.format(
                "LatestFromLibrary",
                &row.library.name.clone().unwrap_or_default(),
            );
            poster_row(title, row.items)
        })
        .collect_view()
}
