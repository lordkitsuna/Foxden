//! `PosterCard`: an item's primary image, name and year, linking to the
//! item's page (folders: their contents).

use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::web_router::BASE_PATH;

/// The image width asked for: twice the default card, for sharp
/// pictures on dense screens.
const IMAGE_WIDTH: u32 = 320;

/// One card of a poster grid.
#[component]
pub fn PosterCard(item: BaseItemDto) -> impl IntoView {
    let id = item.id.to_string();
    let aspect = item.primary_image_aspect_ratio.unwrap_or(2.0 / 3.0);
    let image = item
        .image_tags
        .as_ref()
        .and_then(|tags| tags.get("Primary"))
        .map(|tag| {
            format!("/Items/{id}/Images/Primary?fillWidth={IMAGE_WIDTH}&quality=90&tag={tag}")
        });
    let href = if item.is_folder == Some(true) {
        format!("{BASE_PATH}/library/{id}")
    } else {
        format!("{BASE_PATH}/item/{id}")
    };
    let name = item.name.clone().unwrap_or_default();
    let year = item.production_year.map(|year| year.to_string());
    view! {
        <a class="card" href=href>
            <div class="image" style=format!("--aspect:{aspect:.4}")>
                {image.map(|src| view! { <img src=src alt="" loading="lazy" decoding="async"/> })}
            </div>
            <span class="name">{name}</span>
            {year.map(|year| view! { <span class="year">{year}</span> })}
        </a>
    }
}
