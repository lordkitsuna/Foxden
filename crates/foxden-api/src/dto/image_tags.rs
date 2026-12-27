//! The image fields of item DTOs (`DtoService`'s image parts): tags of an
//! item's own images, its series' or album's primary image, and the logo,
//! thumb and backdrops it inherits from its display parents.

use std::collections::BTreeMap;

use foxden_core::ChapterImage;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::ImageType;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDto;

use crate::DtoOptions;
use crate::RelatedItems;

/// `ImageProcessor.GetImageCacheTag`: the MD5 of the item's path followed
/// by the image file's write time in ticks.
#[must_use]
pub fn image_tag(owner: &Item, image: &ItemImage) -> String {
    let ticks = image
        .date_modified
        .map_or(0, foxden_core::dotnet_date::ticks);
    let path = owner.path.as_deref().unwrap_or_default();
    foxden_core::md5_guid(&format!("{path}{ticks}"))
        .simple()
        .to_string()
}

/// `ImageProcessor.GetImageCacheTag` for a chapter's picture of `owner`.
#[must_use]
pub fn chapter_image_tag(owner: &Item, image: &ChapterImage) -> String {
    let ticks = foxden_core::dotnet_date::ticks(image.date_modified);
    let path = owner.path.as_deref().unwrap_or_default();
    foxden_core::md5_guid(&format!("{path}{ticks}"))
        .simple()
        .to_string()
}

/// The DTO's image fields, collected before they are written.
#[derive(Default)]
struct ImageFields {
    blurhashes: BTreeMap<String, BTreeMap<String, String>>,
}

impl ImageFields {
    /// `GetTagAndFillBlurhash`: the tag, and the blurhash under it.
    fn tag(&mut self, owner: &Item, image: &ItemImage) -> String {
        let tag = image_tag(owner, image);
        if let Some(hash) = image.blurhash.as_ref().filter(|hash| !hash.is_empty()) {
            self.blurhashes
                .entry(image.kind.as_str().to_owned())
                .or_default()
                .insert(tag.clone(), hash.clone());
        }
        tag
    }

    /// `GetTagsAndFillBlurhashes`: the tags of `images` (all of one kind);
    /// their blurhashes replace that kind's.
    fn tags(&mut self, owner: &Item, images: &[&ItemImage]) -> Vec<String> {
        let mut tags = Vec::with_capacity(images.len());
        let mut hashes = BTreeMap::new();
        for image in images {
            let tag = image_tag(owner, image);
            if let Some(hash) = image.blurhash.as_ref().filter(|hash| !hash.is_empty()) {
                hashes.insert(tag.clone(), hash.clone());
            }
            tags.push(tag);
        }
        if let (Some(first), false) = (images.first(), hashes.is_empty()) {
            self.blurhashes
                .insert(first.kind.as_str().to_owned(), hashes);
        }
        tags
    }

    /// The primary image's tag, if `owner` has one.
    fn primary_tag(&mut self, owner: &Item) -> Option<String> {
        let image = first_of(owner, foxden_core::ImageType::Primary)?;
        Some(self.tag(owner, image))
    }
}

fn first_of(item: &Item, kind: foxden_core::ImageType) -> Option<&ItemImage> {
    item.images.iter().find(|image| image.kind == kind)
}

fn of_kind(item: &Item, kind: foxden_core::ImageType) -> Vec<&ItemImage> {
    item.images
        .iter()
        .filter(|image| image.kind == kind)
        .collect()
}

/// `BaseItem.AllowsMultipleImages`.
const fn allows_multiple(kind: foxden_core::ImageType) -> bool {
    matches!(
        kind,
        foxden_core::ImageType::Backdrop
            | foxden_core::ImageType::Screenshot
            | foxden_core::ImageType::Chapter
    )
}

fn limit(options: &DtoOptions, kind: foxden_core::ImageType) -> usize {
    let api_kind: ImageType = kind.as_str().parse().expect("image type names match");
    usize::try_from(options.image_limit(api_kind)).unwrap_or(0)
}

/// Fills `dto`'s image fields for `item`.
pub fn add_image_fields(
    dto: &mut BaseItemDto,
    item: &Item,
    options: &DtoOptions,
    related: &RelatedItems,
) {
    let mut fields = ImageFields::default();
    add_people_images(dto, related, &mut fields);
    let backdrop_limit = limit(options, foxden_core::ImageType::Backdrop);
    if backdrop_limit > 0 {
        let mut backdrops = of_kind(item, foxden_core::ImageType::Backdrop);
        backdrops.truncate(backdrop_limit);
        dto.backdrop_image_tags = Some(fields.tags(item, &backdrops));
    }
    if options.enable_images {
        let mut tags = BTreeMap::new();
        for image in item
            .images
            .iter()
            .filter(|image| !allows_multiple(image.kind))
        {
            if limit(options, image.kind) > 0 {
                tags.insert(image.kind.as_str().to_owned(), fields.tag(item, image));
            }
        }
        dto.image_tags = Some(tags);
    }
    if options.contains_field(ItemFields::PrimaryImageAspectRatio) {
        dto.primary_image_aspect_ratio = primary_image_aspect_ratio(item);
    }
    add_related_tags(dto, item, related, &mut fields);
    add_inherited(dto, item, options, related, &mut fields);
    let blurhashes = serde_json::to_value(&fields.blurhashes).expect("strings serialize");
    dto.image_blur_hashes = Some(blurhashes);
}

/// `AttachPeople`'s images: each credited person's primary image tag
/// (its blurhash joins the item's, as `GetTagAndFillBlurhash` does), and,
/// once the item has any blurhash, the person's own view of them: every
/// kind so far, with only the person's image kept.
fn add_people_images(dto: &mut BaseItemDto, related: &RelatedItems, fields: &mut ImageFields) {
    let Some(people) = dto.people.as_mut() else {
        return;
    };
    for person in people {
        let Some(entity) = related.item(ItemId::from_uuid(person.id.into_uuid())) else {
            continue;
        };
        person.primary_image_tag = fields.primary_tag(entity);
        if fields.blurhashes.is_empty() {
            continue;
        }
        let mut own: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for (kind, hashes) in &fields.blurhashes {
            let kept = hashes
                .iter()
                .filter(|(tag, _)| person.primary_image_tag.as_deref() == Some(tag.as_str()))
                .map(|(tag, hash)| (tag.clone(), hash.clone()))
                .collect();
            own.insert(kind.clone(), kept);
        }
        person.image_blur_hashes = Some(serde_json::to_value(own).expect("strings serialize"));
    }
}

/// `AlbumPrimaryImageTag` of songs, `SeriesPrimaryImageTag` of episodes
/// and seasons.
fn add_related_tags(
    dto: &mut BaseItemDto,
    item: &Item,
    related: &RelatedItems,
    fields: &mut ImageFields,
) {
    match item.kind {
        ItemKind::Audio => {
            let album = item.links.parent_id.and_then(|id| related.item(id));
            if let Some(album) = album.filter(|album| album.kind == ItemKind::MusicAlbum) {
                dto.album_primary_image_tag = fields.primary_tag(album);
            }
        }
        ItemKind::Episode | ItemKind::Season => {
            if let Some(series) = item.links.series_id.and_then(|id| related.item(id)) {
                dto.series_primary_image_tag = fields.primary_tag(series);
                // Shown with the series poster, so its shape (whatever
                // the fields asked for).
                let own_primary = dto.image_tags.as_ref().is_some_and(|tags| {
                    tags.contains_key(foxden_core::ImageType::Primary.as_str())
                });
                if !own_primary {
                    dto.primary_image_aspect_ratio = primary_image_aspect_ratio(series);
                }
            }
        }
        _ => {}
    }
}

/// `GetPrimaryImageAspectRatio`: the primary image's width over height;
/// the kind's usual shape for an image not fetched yet or of unknown size.
pub(crate) fn primary_image_aspect_ratio(item: &Item) -> Option<f64> {
    let image = first_of(item, foxden_core::ImageType::Primary)?;
    let is_file = std::path::Path::new(&image.path).is_absolute();
    if is_file && image.width > 0 && image.height > 0 {
        return Some(f64::from(image.width) / f64::from(image.height));
    }
    Some(default_aspect_ratio(item.kind))
}

/// `GetDefaultPrimaryImageAspectRatio` of each kind (0 when it has none).
const fn default_aspect_ratio(kind: ItemKind) -> f64 {
    match kind {
        ItemKind::Movie
        | ItemKind::Trailer
        | ItemKind::BoxSet
        | ItemKind::Series
        | ItemKind::Season
        | ItemKind::Person
        | ItemKind::Year => 2.0 / 3.0,
        ItemKind::Episode | ItemKind::Studio => 16.0 / 9.0,
        ItemKind::Audio
        | ItemKind::MusicAlbum
        | ItemKind::MusicArtist
        | ItemKind::Playlist
        | ItemKind::Genre
        | ItemKind::MusicGenre => 1.0,
        _ => 0.0,
    }
}

/// `SupportsInheritedParentImages`.
const fn inherits_images(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Folder
            | ItemKind::Season
            | ItemKind::MusicAlbum
            | ItemKind::Audio
            | ItemKind::AudioBook
            | ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::Video
            | ItemKind::MusicVideo
            | ItemKind::Trailer
    )
}

/// The limits `AddInheritedImages` uses (art is never inherited: "Emby
/// apps are not using this").
struct InheritedLimits {
    logo: usize,
    thumb: usize,
    backdrop: usize,
}

/// `AddInheritedImages`: up the display parents while the item lacks a
/// logo or thumb, the first parent's logo,
/// thumb (not a library's; a series' wins) and backdrops fill what the
/// item has none of.
fn add_inherited(
    dto: &mut BaseItemDto,
    item: &Item,
    options: &DtoOptions,
    related: &RelatedItems,
    fields: &mut ImageFields,
) {
    if !inherits_images(item.kind) {
        return;
    }
    let limits = InheritedLimits {
        logo: limit(options, foxden_core::ImageType::Logo),
        thumb: limit(options, foxden_core::ImageType::Thumb),
        backdrop: limit(options, foxden_core::ImageType::Backdrop),
    };
    if limits.logo == 0 && limits.thumb == 0 && limits.backdrop == 0 {
        return;
    }
    let own = |kind: foxden_core::ImageType| {
        dto.image_tags
            .as_ref()
            .is_some_and(|tags| tags.contains_key(kind.as_str()))
    };
    let has_logo = own(foxden_core::ImageType::Logo);
    let has_thumb = own(foxden_core::ImageType::Thumb);
    // Jellyfin's loop also runs on past a series, but it decides before
    // taking the first parent: with nothing wanted it never starts.
    let wanted = (!has_logo && limits.logo > 0) || (!has_thumb && limits.thumb > 0);
    if !wanted {
        return;
    }
    let mut parent = related.display_parent(item);
    while let Some(current) = parent {
        inherit_from(dto, current, &limits, (has_logo, has_thumb), fields);
        if !inherits_images(current.kind) {
            break;
        }
        parent = related.display_parent(current);
    }
}

/// One step of `AddInheritedImages` with `parent`.
fn inherit_from(
    dto: &mut BaseItemDto,
    parent: &Item,
    limits: &InheritedLimits,
    (has_logo, has_thumb): (bool, bool),
    fields: &mut ImageFields,
) {
    let parent_id = Some(JfGuid::from(parent.id.as_uuid()));
    if limits.logo > 0
        && !has_logo
        && dto.parent_logo_item_id.is_none()
        && let Some(image) = first_of(parent, foxden_core::ImageType::Logo)
    {
        dto.parent_logo_item_id = parent_id;
        dto.parent_logo_image_tag = Some(fields.tag(parent, image));
    }
    let thumb_parent_allowed =
        !matches!(parent.kind, ItemKind::CollectionFolder | ItemKind::UserView);
    if limits.thumb > 0
        && !has_thumb
        && (dto.parent_thumb_item_id.is_none() || parent.kind == ItemKind::Series)
        && thumb_parent_allowed
        && let Some(image) = first_of(parent, foxden_core::ImageType::Thumb)
    {
        dto.parent_thumb_item_id = parent_id;
        dto.parent_thumb_image_tag = Some(fields.tag(parent, image));
    }
    let has_backdrops = dto
        .backdrop_image_tags
        .as_ref()
        .is_some_and(|tags| !tags.is_empty())
        || dto
            .parent_backdrop_image_tags
            .as_ref()
            .is_some_and(|tags| !tags.is_empty());
    if limits.backdrop > 0 && !has_backdrops {
        let mut backdrops = of_kind(parent, foxden_core::ImageType::Backdrop);
        backdrops.truncate(limits.backdrop);
        if !backdrops.is_empty() {
            dto.parent_backdrop_item_id = parent_id;
            dto.parent_backdrop_image_tags = Some(fields.tags(parent, &backdrops));
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use chrono::Utc;
    use foxden_core::ItemId;

    use super::*;

    #[test]
    fn tags_hash_the_item_path_and_the_image_ticks() {
        let mut item = Item::new(
            ItemId::from_uuid(uuid::Uuid::nil()),
            ItemKind::Movie,
            "Heat",
        );
        item.path = Some("/movies/Heat.mkv".to_owned());
        let time = Utc
            .with_ymd_and_hms(2024, 1, 2, 3, 4, 5)
            .single()
            .expect("time");
        let image = ItemImage::new(
            foxden_core::ImageType::Primary,
            "/movies/poster.jpg".to_owned(),
            Some(time),
        );
        let ticks = foxden_core::dotnet_date::ticks(time);
        let expected = foxden_core::md5_guid(&format!("/movies/Heat.mkv{ticks}"))
            .simple()
            .to_string();
        assert_eq!(image_tag(&item, &image), expected);
        item.path = None;
        let untimed = ItemImage::new(foxden_core::ImageType::Primary, "/x.jpg".to_owned(), None);
        assert_eq!(
            image_tag(&item, &untimed),
            foxden_core::md5_guid("0").simple().to_string(),
            "no path and no date: the ticks alone, 0"
        );
    }
}
