//! `GenreTile`: a genre on a library's Genres tab: its picture or a
//! colour of its own, and its name; it opens the library's first tab
//! filtered by the genre.

use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::card_picture;
use crate::card_picture::CardPicture;
use crate::card_picture::Loading;
use crate::item_image;

/// Backgrounds for genres without a picture, picked by name.
const COLOURS: [&str; 6] = [
    "#3a2d7a", "#7a2d4f", "#1f5e5b", "#6b4a1f", "#24476e", "#5a2a6e",
];

/// One genre tile linking to `href`.
#[component]
pub fn GenreTile(genre: BaseItemDto, href: String) -> impl IntoView {
    let image = item_image::landscape(&genre);
    let name = genre.name.unwrap_or_default();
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
