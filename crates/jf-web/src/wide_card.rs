//! `WideCard`: a landscape card for Continue Watching and Next Up: the
//! item's wide picture, how far it was watched, and for episodes the
//! series name over "S1:E2 · name".

use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;

/// One landscape card.
#[component]
pub fn WideCard(item: BaseItemDto) -> impl IntoView {
    let href = format!("web/item/{}", item.id);
    let image = item_image::landscape(&item);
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
    let name = item.name.clone().unwrap_or_default();
    let (title, subtitle) = if item.r#type == BaseItemKind::Episode {
        let number = match (item.parent_index_number, item.index_number) {
            (Some(season), Some(episode)) => format!("S{season}:E{episode} · "),
            _ => String::new(),
        };
        (
            item.series_name.unwrap_or_default(),
            Some(format!("{number}{name}")),
        )
    } else {
        (name, item.production_year.map(|year| year.to_string()))
    };
    view! {
        <a class="card wide playable" href=href>
            <div class="image" style=format!("--aspect:16/9;background-color:{placeholder}")>
                {image.map(|image| view! { <CardPicture image=image size=card_picture::WIDE loading=Loading::Lazy/> })}
                {progress}
            </div>
            <span class="name">{title}</span>
            {subtitle.map(|text| view! { <span class="year">{text}</span> })}
        </a>
    }
}
