//! Card pictures: an item's own image or, for episodes and the like, its
//! series' or parent's, the way jellyfin-web's cards pick them
//! (`cardBuilder` `getCardImageUrl`), with widths for `srcset` and the
//! blurhash's average colour as a placeholder. The server picks JPEG XL,
//! WebP or JPEG from the browser's `Accept` (ADR 0008, `Vary: Accept`),
//! so one address serves every browser and `<picture>` is not needed.

use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemPerson;
use serde_json::Value;

use crate::blurhash;

/// A card's picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardImage {
    /// The address without a width.
    address: String,
    /// The average colour, `#rrggbb`.
    pub placeholder: Option<String>,
}

impl CardImage {
    /// `kind` of `owner`, tagged `tag`, coloured from `blur_hashes` (an
    /// `ImageBlurHashes` object: kind, then tag, to the hash).
    fn new(owner: &JfGuid, kind: &str, tag: &str, blur_hashes: Option<&Value>) -> Self {
        let path_kind = if kind == "Backdrop" {
            "Backdrop/0"
        } else {
            kind
        };
        let placeholder = blur_hashes
            .and_then(|hashes| hashes.get(kind))
            .and_then(|by_tag| by_tag.get(tag))
            .and_then(Value::as_str)
            .and_then(blurhash::average_colour);
        Self {
            address: format!("Items/{owner}/Images/{path_kind}?quality=90&tag={tag}"),
            placeholder,
        }
    }

    /// Whether this is a picture of `owner` itself.
    pub fn is_of(&self, owner: &JfGuid) -> bool {
        self.address.starts_with(&format!("Items/{owner}/"))
    }

    /// The same picture blurred by the server (the image API's `blur`).
    #[must_use]
    pub fn blurred(self, radius: u32) -> Self {
        Self {
            address: format!("{}&blur={radius}", self.address),
            ..self
        }
    }

    /// The address at `width` pixels.
    pub fn src(&self, width: u32) -> String {
        format!("{}&fillWidth={width}", self.address)
    }

    /// A `srcset` with `widths`.
    pub fn srcset(&self, widths: &[u32]) -> String {
        let mut entries = Vec::with_capacity(widths.len());
        for width in widths {
            entries.push(format!("{} {width}w", self.src(*width)));
        }
        entries.join(", ")
    }
}

/// The picture of chapter `index` of `item`, tagged `tag` (a scene).
pub fn chapter(item: &BaseItemDto, index: usize, tag: &str) -> CardImage {
    let mut image = CardImage::new(&item.id, "Chapter", tag, item.image_blur_hashes.as_ref());
    image.address = format!(
        "Items/{}/Images/Chapter/{index}?quality=90&tag={tag}",
        item.id
    );
    image
}

/// The item's own primary image (an episode's still).
pub fn own_primary(item: &BaseItemDto) -> Option<CardImage> {
    own_tag(item, "Primary").map(|tag| image(item, &item.id, "Primary", tag))
}

/// A tall picture (posters): the item's primary, else its series' (or
/// a track's album's).
pub fn portrait(item: &BaseItemDto) -> Option<CardImage> {
    if let Some(tag) = own_tag(item, "Primary") {
        return Some(image(item, &item.id, "Primary", tag));
    }
    if let (Some(series), Some(tag)) = (&item.series_id, &item.series_primary_image_tag) {
        return Some(image(item, series, "Primary", tag));
    }
    let album = item.album_id.as_ref()?;
    let tag = item.album_primary_image_tag.as_ref()?;
    Some(image(item, album, "Primary", tag))
}

/// A wide picture (Continue Watching, Next Up): the item's thumb or
/// backdrop, else its parent's (or series') thumb or backdrop, else the
/// item's primary image (an episode still is wide already).
pub fn landscape(item: &BaseItemDto) -> Option<CardImage> {
    if let Some(tag) = own_tag(item, "Thumb") {
        return Some(image(item, &item.id, "Thumb", tag));
    }
    if let Some(tag) = item
        .backdrop_image_tags
        .as_ref()
        .and_then(|tags| tags.first())
    {
        return Some(image(item, &item.id, "Backdrop", tag));
    }
    if item.r#type != BaseItemKind::Episode
        && let Some(tag) = own_tag(item, "Primary")
    {
        return Some(image(item, &item.id, "Primary", tag));
    }
    if let (Some(parent), Some(tag)) = (&item.parent_thumb_item_id, &item.parent_thumb_image_tag) {
        return Some(image(item, parent, "Thumb", tag));
    }
    if let (Some(parent), Some(tag)) = (
        &item.parent_backdrop_item_id,
        item.parent_backdrop_image_tags
            .as_ref()
            .and_then(|tags| tags.first()),
    ) {
        return Some(image(item, parent, "Backdrop", tag));
    }
    own_tag(item, "Primary").map(|tag| image(item, &item.id, "Primary", tag))
}

/// The backdrop of `item`, else of the item it takes one from (a
/// season's or episode's series), for item pages.
pub fn backdrop(item: &BaseItemDto) -> Option<CardImage> {
    if let Some(tag) = item
        .backdrop_image_tags
        .as_ref()
        .and_then(|tags| tags.first())
    {
        return Some(image(item, &item.id, "Backdrop", tag));
    }
    let owner = item.parent_backdrop_item_id.as_ref()?;
    let tag = item.parent_backdrop_image_tags.as_ref()?.first()?;
    Some(image(item, owner, "Backdrop", tag))
}

/// The logo of `item`, else of the item it takes its logo from (an
/// episode's series), as jellyfin-web's details page picks it.
pub fn logo(item: &BaseItemDto) -> Option<CardImage> {
    if let Some(tag) = own_tag(item, "Logo") {
        return Some(image(item, &item.id, "Logo", tag));
    }
    let owner = item.parent_logo_item_id.as_ref()?;
    let tag = item.parent_logo_image_tag.as_ref()?;
    Some(image(item, owner, "Logo", tag))
}

/// A person's photo (cast and crew).
pub fn person(person: &BaseItemPerson) -> Option<CardImage> {
    let tag = person.primary_image_tag.as_ref()?;
    Some(CardImage::new(
        &person.id,
        "Primary",
        tag,
        person.image_blur_hashes.as_ref(),
    ))
}

fn own_tag<'a>(item: &'a BaseItemDto, kind: &str) -> Option<&'a String> {
    item.image_tags.as_ref().and_then(|tags| tags.get(kind))
}

/// `kind` of `owner`, tagged `tag`, with the colour from `item`'s
/// blurhashes (jellyfin-web reads them from the card's own item too).
fn image(item: &BaseItemDto, owner: &JfGuid, kind: &str, tag: &str) -> CardImage {
    CardImage::new(owner, kind, tag, item.image_blur_hashes.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guid(text: &str) -> JfGuid {
        text.parse().expect("a GUID")
    }

    #[test]
    fn episodes_borrow_their_series_pictures() {
        let series = guid("11111111111111111111111111111111");
        let episode = BaseItemDto {
            id: guid("22222222222222222222222222222222"),
            r#type: BaseItemKind::Episode,
            series_id: Some(series),
            series_primary_image_tag: Some("p".to_owned()),
            parent_backdrop_item_id: Some(series),
            parent_backdrop_image_tags: Some(vec!["b".to_owned()]),
            image_blur_hashes: Some(
                serde_json::json!({"Backdrop": {"b": "LEHV6nWB2yk8pyo0adR*.7kCMdnj"}}),
            ),
            ..BaseItemDto::default()
        };
        let wide = landscape(&episode).expect("the series backdrop");
        assert_eq!(
            wide.src(320),
            "Items/11111111111111111111111111111111/Images/Backdrop/0?quality=90&tag=b&fillWidth=320"
        );
        assert_eq!(
            wide.placeholder.as_deref(),
            Some("#979695"),
            "from the blurhash"
        );
        let tall = portrait(&episode).expect("the series poster");
        assert!(
            tall.srcset(&[180, 360]).ends_with("fillWidth=360 360w"),
            "{}",
            tall.srcset(&[180, 360])
        );
        assert_eq!(tall.placeholder, None, "no hash for it");
    }
}
