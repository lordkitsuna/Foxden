//! An item's page, as jellyfin-web's details page shows it: the hero
//! (backdrop, poster, name, facts, actions), the details (overview,
//! genres, people, links), the player island for videos (until P15.9),
//! a series' next up and seasons, a season's episodes, an episode's
//! season, cast and crew, special features and more like this. Folders
//! without a page of their own lead to their contents.

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::enums::MediaType;
use jf_model::generated::enums::PersonKind;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemPerson;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::item_actions::ActionState;
use crate::item_details;
use crate::item_details::ItemDetails;
use crate::item_groups::ItemGroups;
use crate::item_hero::ItemHero;
use crate::item_image;
use crate::item_link;
use crate::item_row::ItemRow;
use crate::item_sections::ItemSections;
use crate::music_rows::MusicRows;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::person_card::PersonCard;
use crate::poster_card::PosterCard;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::tv_rows::TvRows;
use crate::user_data_change;
use crate::video_player::PlaybackTarget;
use crate::video_player::PlayerLabels;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;
use crate::wide_card::WideCard;

/// `GET /web/item/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let shell = ShellData::load(&state.api, &caller).await?;
    let shell = shell.in_section(Section::Other);
    let item: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    if !item_link::has_details_page(&item) {
        return Ok(Redirect::to(&caller.base().web(&format!("library/{id}"))).into_response());
    }
    let sections = ItemSections::load(&state.api, &caller, &item).await?;
    let target = (item.media_type == MediaType::Video)
        .then(|| {
            caller
                .token()
                .map(|token| playback_target(&item, &caller, token))
        })
        .flatten();
    let hydration = if target.is_some() {
        Hydration::Islands
    } else {
        Hydration::None
    };
    let title = item.name.clone().unwrap_or_default();
    let actions = ActionState::from_item(&item, target.is_some());
    let rows = item_details::detail_rows(&item, sections.tv.credits.as_ref());
    let people = People::from_item(&item);
    let ItemSections {
        special_features,
        similar,
        tv,
        music,
        groups,
    } = sections;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <ItemHero item=item.clone() actions=actions/>
                <ItemDetails item=item rows=rows/>
                {target.map(|target| view! { <div class="player-wrap" id="player"><VideoPlayer target=target/></div> })}
                <TvRows lists=tv/>
                <MusicRows lists=music/>
                <ItemGroups groups=groups/>
                <PeopleRows people=people/>
                <ExtraRows special_features=special_features similar=similar/>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration,
    };
    Ok(page_shell::render(page, body))
}

/// The special features and more like this rows.
#[component]
fn ExtraRows(special_features: Vec<BaseItemDto>, similar: Vec<BaseItemDto>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let specials = (!special_features.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("SpecialFeatures").to_owned()>
                {special_features.into_iter().map(|item| view! { <WideCard item=item/> }).collect_view()}
            </ItemRow>
        }
    });
    let similar = (!similar.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("HeaderMoreLikeThis").to_owned()>
                {similar.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
            </ItemRow>
        }
    });
    view! { {specials} {similar} }
}

/// An item's people as jellyfin-web splits them: guest stars apart from
/// the rest of the cast and crew, which is headed "People" for music,
/// books and photos.
#[derive(Debug, Clone)]
struct People {
    heading: &'static str,
    cast: Vec<BaseItemPerson>,
    guests: Vec<BaseItemPerson>,
}

impl People {
    fn from_item(item: &BaseItemDto) -> Self {
        let (guests, cast): (Vec<BaseItemPerson>, Vec<BaseItemPerson>) = item
            .people
            .iter()
            .flatten()
            .cloned()
            .partition(|person| person.r#type == PersonKind::GuestStar);
        let heading = if matches!(
            item.media_type,
            MediaType::Audio | MediaType::Book | MediaType::Photo
        ) || item.r#type == BaseItemKind::MusicAlbum
        {
            "People"
        } else {
            "HeaderCastAndCrew"
        };
        Self {
            heading,
            cast,
            guests,
        }
    }
}

/// The cast and crew row and the guest stars row.
#[component]
fn PeopleRows(people: People) -> impl IntoView {
    let text = expect_context::<Translations>();
    let cast = (!people.cast.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get(people.heading).to_owned()>
                {people.cast.into_iter().map(|person| view! { <PersonCard person=person/> }).collect_view()}
            </ItemRow>
        }
    });
    let guests = (!people.guests.is_empty()).then(|| {
        view! {
            <ItemRow title=text.get("HeaderGuestCast").to_owned()>
                {people.guests.into_iter().map(|person| view! { <PersonCard person=person/> }).collect_view()}
            </ItemRow>
        }
    });
    view! { {cast} {guests} }
}

/// What the player island needs for `item`.
fn playback_target(item: &BaseItemDto, caller: &Caller, token: &str) -> PlaybackTarget {
    let text = caller.translations();
    PlaybackTarget {
        item_id: item.id.to_string(),
        api: BrowserApi::new(caller.authorization()),
        start_ticks: item
            .user_data
            .as_ref()
            .map_or(0, |data| data.playback_position_ticks),
        device_id: caller.device_id().to_owned(),
        api_key: token.to_owned(),
        poster: item_image::backdrop(item).map(|image| image.src(1280)),
        labels: PlayerLabels {
            play: text.get("Play").to_owned(),
            no_stream: text.get("PlaybackErrorNoCompatibleStream").to_owned(),
            failed: text.get("HeaderPlaybackError").to_owned(),
        },
    }
}
