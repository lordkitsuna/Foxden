//! `PosterCard`: an item's primary image, name and year (or a line of the
//! page's own), linking to the item's page (folders: their contents).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::display_choices::DisplayChoices;
use crate::icon::CardPlaceholder;
use crate::item_image;
use crate::item_link;
use crate::item_menu::ItemMenuButton;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;

/// One card of a poster grid.
#[component]
pub fn PosterCard(
    item: BaseItemDto,
    #[prop(optional_no_strip)] href: Option<String>,
    #[prop(optional_no_strip)] subtitle: Option<String>,
) -> impl IntoView {
    let square = use_context::<DisplayChoices>()
        .unwrap_or_default()
        .square_music
        && is_music(item.r#type);
    let aspect = if square {
        1.0
    } else {
        item.primary_image_aspect_ratio
            .unwrap_or_else(|| default_aspect(item.r#type))
    };
    let image = SpoilerProtection::current().image(&item, item_image::portrait(&item));
    let placeholder = image
        .as_ref()
        .and_then(|image| image.placeholder.clone())
        .unwrap_or_default();
    let marks = card_marks(&item);
    let kind = item.r#type;
    let is_folder = item.is_folder == Some(true);
    let href = href.unwrap_or_else(|| item_link::href(&item));
    let class = if is_folder { "card" } else { "card playable" };
    let name = item.name.clone().unwrap_or_default();
    let id = item.id.to_string();
    let year = subtitle.or_else(|| item.production_year.map(|year| year.to_string()));
    // A link cannot hold buttons: the menu button sits beside it.
    view! {
        <div class="card-frame">
            <a class=class href=href data-id=id>
                <div class="image" style=format!("--aspect:{aspect:.4};background-color:{placeholder}")>
                    {match image {
                        Some(image) => view! { <CardPicture image=image size=card_picture::POSTER loading=Loading::Lazy/> }.into_any(),
                        None => view! { <CardPlaceholder kind=kind/> }.into_any(),
                    }}
                    {marks}
                </div>
                <span class="name">{name}</span>
                {year.map(|year| view! { <span class="year">{year}</span> })}
            </a>
            <ItemMenuButton item=item/>
        </div>
    }
}

/// The shape of a card without a picture: square for music and
/// playlists (jellyfin-web's playlist cards), else a poster's 2:3.
fn default_aspect(kind: BaseItemKind) -> f64 {
    if is_music(kind) || kind == BaseItemKind::Playlist {
        1.0
    } else {
        2.0 / 3.0
    }
}

/// Albums, tracks and artists.
fn is_music(kind: BaseItemKind) -> bool {
    matches!(
        kind,
        BaseItemKind::MusicAlbum | BaseItemKind::MusicArtist | BaseItemKind::Audio
    )
}

/// The played check or the unplayed count (series), the number of
/// versions, and the progress bar.
fn card_marks(item: &BaseItemDto) -> impl IntoView + use<> {
    let text = expect_context::<Translations>();
    let data = item.user_data.as_ref();
    let unplayed = data
        .and_then(|data| data.unplayed_item_count)
        .filter(|count| *count > 0);
    let played = data.is_some_and(|data| data.played);
    let badge = match (unplayed, played) {
        (Some(count), _) => Some(view! { <span class="badge">{count}</span> }.into_any()),
        (None, true) => Some(
            view! { <span class="badge played" title=text.get("Played")>"✓"</span> }.into_any(),
        ),
        (None, false) => None,
    };
    let progress = data
        .and_then(|data| data.played_percentage)
        .filter(|percent| *percent > 0.0 && !played)
        .map(|percent| view! { <span class="progress"><span style=format!("width:{percent:.1}%")></span></span> });
    // jellyfin-web's `mediaSourceIndicator`: how many versions (ADR 0080).
    let versions = item
        .media_source_count
        .filter(|count| *count > 1)
        .map(|count| view! { <span class="badge versions" title=text.get("LabelVersion")>{count}</span> });
    view! { {badge} {versions} {progress} }
}
