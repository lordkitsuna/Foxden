//! Image addresses for cards: an item's own picture or, for episodes and
//! the like, its series' or parent's, the way jellyfin-web's cards pick
//! them (`cardBuilder` `getCardImageUrl`). Relative to `<base href>`.

use jf_model::JfGuid;
use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;

/// A tall picture (posters): the item's primary, else its series'.
pub fn portrait(item: &BaseItemDto, width: u32) -> Option<String> {
    if let Some(tag) = item
        .image_tags
        .as_ref()
        .and_then(|tags| tags.get("Primary"))
    {
        return Some(url(&item.id, "Primary", tag, width));
    }
    let series = item.series_id.as_ref()?;
    let tag = item.series_primary_image_tag.as_ref()?;
    Some(url(series, "Primary", tag, width))
}

/// A wide picture (Continue Watching, Next Up): the item's thumb or
/// backdrop, else its parent's (or series') thumb or backdrop, else the
/// item's primary image (an episode still is wide already).
pub fn landscape(item: &BaseItemDto, width: u32) -> Option<String> {
    let own = |kind: &str| item.image_tags.as_ref().and_then(|tags| tags.get(kind));
    if let Some(tag) = own("Thumb") {
        return Some(url(&item.id, "Thumb", tag, width));
    }
    if let Some(tag) = item
        .backdrop_image_tags
        .as_ref()
        .and_then(|tags| tags.first())
    {
        return Some(url(&item.id, "Backdrop/0", tag, width));
    }
    if item.r#type != BaseItemKind::Episode
        && let Some(tag) = own("Primary")
    {
        return Some(url(&item.id, "Primary", tag, width));
    }
    if let (Some(parent), Some(tag)) = (&item.parent_thumb_item_id, &item.parent_thumb_image_tag) {
        return Some(url(parent, "Thumb", tag, width));
    }
    if let (Some(parent), Some(tag)) = (
        &item.parent_backdrop_item_id,
        item.parent_backdrop_image_tags
            .as_ref()
            .and_then(|tags| tags.first()),
    ) {
        return Some(url(parent, "Backdrop/0", tag, width));
    }
    own("Primary").map(|tag| url(&item.id, "Primary", tag, width))
}

fn url(id: &JfGuid, kind: &str, tag: &str, width: u32) -> String {
    format!("Items/{id}/Images/{kind}?fillWidth={width}&quality=90&tag={tag}")
}
