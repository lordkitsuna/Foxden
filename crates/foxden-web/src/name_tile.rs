//! `NameTile`: a genre or studio on a library's Genres or Networks tab:
//! its picture or a colour of its own, and its name; it opens the
//! library's first tab narrowed to it.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;

/// Backgrounds for names without a picture, picked by name.
const COLOURS: [&str; 6] = [
    "#6b3a1f", "#5a2a3e", "#2f4d33", "#6b551f", "#24414e", "#4a2a22",
];

/// One tile for `item` (a genre or studio) linking to `href`.
#[component]
pub fn NameTile(item: BaseItemDto, href: String) -> impl IntoView {
    let image = item_image::landscape(&item);
    let name = item.name.unwrap_or_default();
    let pick = name.bytes().fold(7_usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    let style = format!("--tile:{}", COLOURS[pick % COLOURS.len()]);
    view! {
        <a class="tile genre" href=href style=style>
            {image.map(|image| view! { <CardPicture image=image size=card_picture::WIDE loading=Loading::Lazy/> })}
            <span class="label">{name}</span>
        </a>
    }
}
