//! `WideCard`: a landscape card for Continue Watching and Next Up: the
//! item's wide picture, how far it was watched, and for episodes the
//! series name over "S1:E2 - name" (jellyfin-web's display name); on
//! the home page, with its menu (`CardMenu`).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_menu::CardMenu;
use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::icon::CardPlaceholder;
use crate::item_image;
use crate::item_menu::ItemMenuButton;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;

/// Which picture a wide card shows for an episode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CardArt {
    /// jellyfin-web's default: the series' thumb before the episode's
    /// still (Continue Watching, Next Up).
    #[default]
    Inherited,
    /// The episode's own still first (episodes of one season, and the
    /// home page's rows for a user asking for episode images); other
    /// items keep their wide picture.
    Own,
}

/// One landscape card, with the home rows' menu when `menu_next` names
/// the page its forms return to.
#[component]
pub fn WideCard(
    item: BaseItemDto,
    #[prop(optional)] art: CardArt,
    #[prop(optional)] menu_next: Option<&'static str>,
) -> impl IntoView {
    let menu = match menu_next {
        Some(next) => view! { <CardMenu item=item.clone() next=next/> }.into_any(),
        None => view! { <ItemMenuButton item=item.clone()/> }.into_any(),
    };
    let href = format!("web/item/{}", item.id);
    let own = (art == CardArt::Own && item.r#type == BaseItemKind::Episode)
        .then(|| item_image::own_primary(&item))
        .flatten();
    let image =
        SpoilerProtection::current().image(&item, own.or_else(|| item_image::landscape(&item)));
    let placeholder = image
        .as_ref()
        .and_then(|image| image.placeholder.clone())
        .unwrap_or_default();
    let progress = item
        .user_data
        .as_ref()
        .and_then(|data| data.played_percentage)
        .filter(|percent| *percent > 0.0)
        .map(|percent| view! { <span class="progress"><span style=format!("width:{percent:.1}%")></span></span> });
    let text = expect_context::<Translations>();
    let kind = item.r#type;
    let name = item_name::display_name(&item, ParentInfo::Include, text);
    let (title, subtitle) = if item.r#type == BaseItemKind::Episode {
        (item.series_name.unwrap_or_default(), Some(name))
    } else {
        (name, item.production_year.map(|year| year.to_string()))
    };
    let card = view! {
        <a class="card wide playable" href=href>
            <div class="image" style=format!("--aspect:16/9;background-color:{placeholder}")>
                {match image {
                    Some(image) => view! { <CardPicture image=image size=card_picture::WIDE loading=Loading::Lazy/> }.into_any(),
                    None => view! { <CardPlaceholder kind=kind/> }.into_any(),
                }}
                {progress}
            </div>
            <span class="name">{title}</span>
            {subtitle.map(|text| view! { <span class="year">{text}</span> })}
        </a>
    };
    // A link cannot hold buttons: the menu sits beside it.
    view! { <div class="card-frame">{card} {menu}</div> }
}
