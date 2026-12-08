//! `LibraryTile`: a library on the home page: its image or a colour of
//! its own, its icon and name.

use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;

const IMAGE_WIDTH: u32 = 640;
/// Tile backgrounds for libraries without an image, picked by name.
const GRADIENTS: [&str; 5] = [
    "linear-gradient(135deg,#6c5cff,#00a4dc)",
    "linear-gradient(135deg,#ff5e62,#8e2de2)",
    "linear-gradient(135deg,#11998e,#38ef7d)",
    "linear-gradient(135deg,#f7971e,#d4145a)",
    "linear-gradient(135deg,#1e3c72,#2a5298)",
];

/// One library tile.
#[component]
pub fn LibraryTile(view: BaseItemDto) -> impl IntoView {
    let id = view.id.to_string();
    let name = view.name.unwrap_or_default();
    let image = view
        .image_tags
        .as_ref()
        .and_then(|tags| tags.get("Primary"))
        .map(|tag| {
            format!("Items/{id}/Images/Primary?fillWidth={IMAGE_WIDTH}&quality=85&tag={tag}")
        });
    let pick = name.bytes().fold(7_usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    let background = format!("--tile:{}", GRADIENTS[pick % GRADIENTS.len()]);
    let icon = IconName::for_collection(view.collection_type);
    view! {
        <a class="tile" href=format!("web/library/{id}") style=background>
            {image.map(|src| view! { <img src=src alt="" loading="lazy" decoding="async"/> })}
            <span class="label">
                <Icon name=icon/>
                {name}
            </span>
        </a>
    }
}
