//! An item's page, as jellyfin-web's details page shows it: the hero
//! (backdrop, poster, name, facts, actions), the details (overview,
//! genres, people, links), the player island for videos (until P15.9),
//! a series' next up and seasons, a season's episodes, an episode's
//! season, cast and crew, special features and more like this. Folders
//! without a page of their own lead to their contents.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::enums::PersonKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::BaseItemPerson;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::item_actions::ActionState;
use crate::item_details;
use crate::item_details::ItemDetails;
use crate::item_groups::ItemGroups;
use crate::item_hero::ItemHero;
use crate::item_link;
use crate::item_more_menu::MoreMenu;
use crate::item_row::ItemRow;
use crate::item_sections::ItemSections;
use crate::list_entries::ListEntries;
use crate::list_entries::ListEntriesView;
use crate::music_entries;
use crate::music_rows::MusicRows;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::person_card::PersonCard;
use crate::playback_target;
use crate::player::PlaybackTarget;
use crate::poster_card::PosterCard;
use crate::scene_row::SceneRow;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::theme_media::ThemeMedia;
use crate::theme_media::ThemeMediaMarker;
use crate::translations::Translations;
use crate::tv_rows::TvRows;
use crate::user_data_change;
use crate::version_choice::VersionChoice;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;
use crate::wide_card::WideCard;

/// The most songs an artist's "Play" queues.
const ARTIST_SONGS: u32 = 300;

/// The item page's query: the version to play (ADR 0080).
#[derive(Debug, Default, Deserialize)]
pub struct ItemQuery {
    #[serde(default)]
    version: Option<String>,
}

/// `GET /web/item/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(query): Query<ItemQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    // The calls that need nothing from each other run together.
    let item_path = format!("/Items/{id}");
    let (shell, item) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state.api.get::<BaseItemDto>(&caller, &item_path),
    );
    let shell = shell?.in_section(Section::Other);
    let item = item?;
    if !item_link::has_details_page(&item) {
        return Ok(Redirect::to(&caller.base().web(&format!("library/{id}"))).into_response());
    }
    let theme = async {
        match caller.token() {
            Some(token) => ThemeMedia::load(&state.api, &caller, &item, shell.theme, token).await,
            None => Ok(None),
        }
    };
    let songs = async {
        if item.r#type == BaseItemKind::MusicArtist {
            artist_songs(&state.api, &caller, &item).await.map(Some)
        } else {
            Ok(None)
        }
    };
    let (sections, list, target, theme, songs, tracking) = futures_util::join!(
        ItemSections::load(&state.api, &caller, &item),
        ListEntries::load(&state.api, &caller, &item, &shell),
        video_target(&state.api, &caller, &item, &shell, query.version.as_deref()),
        theme,
        songs,
        channel_tracking(&state.api, &caller, &item, &shell),
    );
    let (sections, list, target, theme) = (sections?, list?, target?, theme?);
    let music_queue = music_queue(&item, &sections.music.tracks, songs?.as_deref());
    let shell = if music_queue.is_some() {
        shell.with_music_player(&caller)
    } else {
        shell
    };
    let hydration = Hydration::needed_by(target.is_some() || shell.music.is_some());
    let title = item.name.clone().unwrap_or_default();
    let mut actions = ActionState::from_item(&item, target.is_some());
    if let Some(queue) = music_queue {
        actions = actions.with_music_queue(queue);
    }
    if shell.is_administrator {
        actions = actions.with_editor();
    }
    let mut more = MoreMenu::for_item(&item, &shell, caller.base(), caller.token());
    if let Some(tracked) = tracking {
        more = more.with_tracking(tracked);
    }
    actions = actions.with_more(more);
    let rows = item_details::detail_rows(&item, sections.tv.credits.as_ref());
    let scenes = item.clone();
    let versions = target
        .as_ref()
        .map(|target| (item.clone(), target.media_source_id.clone()));
    let people = People::from_item(&item);
    let ItemSections {
        special_features,
        similar,
        tv,
        music,
        groups,
    } = sections;
    let spoilers = shell.spoilers;
    let display = shell.display;
    let no_banner = !shell.display.details_banner;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <ItemHero item=item.clone() actions=actions no_banner=no_banner/>
                {theme.map(|media| view! { <ThemeMediaMarker media=media/> })}
                <ItemDetails item=item rows=rows/>
                {versions.map(|(item, chosen)| view! { <VersionChoice item=item chosen=chosen/> })}
                {target.map(|target| view! { <div class="player-wrap" id="player"><VideoPlayer target=target/></div> })}
                <TvRows lists=tv/>
                <MusicRows lists=music/>
                <ItemGroups groups=groups/>
                {list.map(|list| view! { <ListEntriesView list=list/> })}
                <PeopleRows people=people/>
                <SceneRow item=scenes/>
                <ExtraRows special_features=special_features similar=similar/>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// An item's channel tracking, as the API answers it (ADR 0083).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tracking {
    trackable: bool,
    tracked: bool,
}

/// Whether `item`'s channel (a series of the user's own libraries, which
/// the item is or is in) is tracked for the home Next Up; `None` when
/// it is no such channel, or the answer did not come (the menu then
/// leaves the entry out).
async fn channel_tracking(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    shell: &ShellData,
) -> Option<bool> {
    if !matches!(
        item.r#type,
        BaseItemKind::Series | BaseItemKind::Season | BaseItemKind::Episode
    ) {
        return None;
    }
    let path = format!("/foxden/Users/{}/Items/{}/Tracked", shell.user_id, item.id);
    let tracking = api.get::<Tracking>(caller, &path).await.ok()?;
    tracking.trackable.then_some(tracking.tracked)
}

/// The video player's target for `item`, if it is a video, playing
/// its media source `version` (its own without one), for the user the
/// page's `shell` read.
async fn video_target(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    shell: &ShellData,
    version: Option<&str>,
) -> Result<Option<PlaybackTarget>, ApiFailure> {
    match caller.token() {
        Some(token) if item.media_type == MediaType::Video => {
            let user_id = shell.user_id.clone();
            let settings = shell.settings.clone();
            let target =
                playback_target::load(api, caller, item, token, user_id, version, settings).await?;
            Ok(Some(target))
        }
        _ => Ok(None),
    }
}

/// An artist's songs by album, for its "Play".
async fn artist_songs(
    api: &ApiClient,
    caller: &Caller,
    artist: &BaseItemDto,
) -> Result<Vec<BaseItemDto>, ApiFailure> {
    let path = format!(
        "/Items?ArtistIds={}&IncludeItemTypes=Audio&Recursive=true\
         &SortBy=ProductionYear,Album,ParentIndexNumber,IndexNumber,SortName&Limit={ARTIST_SONGS}",
        artist.id
    );
    let songs: BaseItemDtoQueryResult = api.get(caller, &path).await?;
    Ok(songs.items)
}

/// What "Play" hands the music player (ADR 0035): an album's tracks
/// (`tracks`), a track, or an artist's songs (`artist_songs`); `None`
/// for other items.
fn music_queue(
    item: &BaseItemDto,
    tracks: &[BaseItemDto],
    artist_songs: Option<&[BaseItemDto]>,
) -> Option<String> {
    match item.r#type {
        BaseItemKind::MusicAlbum => music_entries::json(tracks),
        BaseItemKind::Audio => music_entries::json(std::slice::from_ref(item)),
        BaseItemKind::MusicArtist => artist_songs.and_then(music_entries::json),
        _ => None,
    }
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
