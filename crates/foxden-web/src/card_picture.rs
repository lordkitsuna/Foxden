//! `CardPicture`: an `<img>` with a `srcset` of widths, so the browser
//! loads the size the card and screen need.

use leptos::prelude::*;

use crate::item_image::CardImage;

/// Whether the image loads only near the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loading {
    Lazy,
    Eager,
}

/// The widths and the `sizes` hint of one kind of picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureSizes {
    pub widths: &'static [u32],
    pub sizes: &'static str,
}

impl PictureSizes {
    /// The plain `src`'s width (the middle one): what a browser without
    /// `srcset` loads, and what another picture of the same image takes
    /// to be the same request (the player's poster, the hero's backdrop).
    pub fn middle_width(self) -> u32 {
        self.widths[self.widths.len() / 2]
    }
}

/// Grid and row posters (about 170 px, wider on large screens or with
/// the size slider).
pub const POSTER: PictureSizes = PictureSizes {
    widths: &[180, 270, 360, 540],
    sizes: "(max-width: 500px) 45vw, 200px",
};
/// Landscape cards and library tiles.
pub const WIDE: PictureSizes = PictureSizes {
    widths: &[320, 480, 640, 960],
    sizes: "300px",
};
/// The poster on an item's page.
pub const HERO_POSTER: PictureSizes = PictureSizes {
    widths: &[240, 360, 480, 720],
    sizes: "(max-width: 640px) 150px, 240px",
};
/// A full-width backdrop.
pub const BACKDROP: PictureSizes = PictureSizes {
    widths: &[960, 1440, 1920, 2560],
    sizes: "100vw",
};

/// The picture of `image` at `size`.
#[component]
pub fn CardPicture(
    image: CardImage,
    size: PictureSizes,
    loading: Loading,
    #[prop(optional)] class: Option<&'static str>,
) -> impl IntoView {
    let src = image.src(size.middle_width());
    let lazy = (loading == Loading::Lazy).then_some("lazy");
    view! {
        <img
            class=class
            src=src
            srcset=image.srcset(size.widths)
            sizes=size.sizes
            alt=""
            loading=lazy
            decoding="async"
        />
    }
}
