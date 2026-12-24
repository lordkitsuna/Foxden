//! `DtoOptions`: which parts of a `BaseItemDto` a request wants
//! (`MediaBrowser.Controller.Dto.DtoOptions` and the API's
//! `AddClientFields`/`AddAdditionalDtoOptions`).

use foxden_db::ItemLists;
use foxden_model::generated::enums::ImageType;
use foxden_model::generated::enums::ItemFields;

use crate::ApiError;
use crate::QueryParams;

/// Every image type (Jellyfin's `AllImageTypes`).
const ALL_IMAGE_TYPES: [ImageType; 13] = [
    ImageType::Primary,
    ImageType::Art,
    ImageType::Backdrop,
    ImageType::Banner,
    ImageType::Logo,
    ImageType::Thumb,
    ImageType::Disc,
    ImageType::Box,
    ImageType::Screenshot,
    ImageType::Menu,
    ImageType::Chapter,
    ImageType::BoxRear,
    ImageType::Profile,
];

/// Optional `BaseItemDto` parts and image settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtoOptions {
    pub fields: Vec<ItemFields>,
    pub image_types: Vec<ImageType>,
    /// Images per type (`int.MaxValue` unless asked).
    pub image_type_limit: i32,
    pub enable_images: bool,
    pub enable_user_data: bool,
}

impl Default for DtoOptions {
    /// No extra fields; every image type; user data on.
    fn default() -> Self {
        Self {
            fields: Vec::new(),
            image_types: ALL_IMAGE_TYPES.to_vec(),
            image_type_limit: i32::MAX,
            enable_images: true,
            enable_user_data: true,
        }
    }
}

impl DtoOptions {
    /// `new DtoOptions()`: every field but `SeasonUserData` and
    /// `RefreshState`, plus the client's fields (`AddClientFields`).
    #[must_use]
    pub fn all_fields(client: Option<&str>) -> Self {
        let mut options = Self {
            fields: ItemFields::ALL
                .iter()
                .copied()
                .filter(|field| {
                    !matches!(field, ItemFields::SeasonUserData | ItemFields::RefreshState)
                })
                .collect(),
            ..Self::default()
        };
        options.add_client_fields(client);
        options
    }

    /// The options of a list request: `fields`, plus the counts some
    /// clients always get (`AddClientFields`), and `enableImages`,
    /// `enableUserData`, `imageTypeLimit`, `enableImageTypes`.
    ///
    /// # Errors
    /// A bool or number parameter does not parse (400).
    pub fn from_query(query: &QueryParams, client: Option<&str>) -> Result<Self, ApiError> {
        let mut options = Self {
            fields: query.comma_list("fields"),
            enable_images: query.optional_bool("enableImages")?.unwrap_or(true),
            ..Self::default()
        };
        options.add_client_fields(client);
        if let Some(limit) = query.optional::<i32>("imageTypeLimit")? {
            options.image_type_limit = limit;
        }
        if let Some(enable) = query.optional_bool("enableUserData")? {
            options.enable_user_data = enable;
        }
        let image_types: Vec<ImageType> = query.comma_list("enableImageTypes");
        if !image_types.is_empty() {
            options.image_types = image_types;
        }
        Ok(options)
    }

    /// Whether the request asked for `field`.
    #[must_use]
    pub fn contains_field(&self, field: ItemFields) -> bool {
        self.fields.contains(&field)
    }

    /// Adds `field` unless present.
    pub fn add_field(&mut self, field: ItemFields) {
        if !self.contains_field(field) {
            self.fields.push(field);
        }
    }

    /// The lists the DTOs of a page show, to load its items with: the
    /// credits only for `People`, the provider ids for `ProviderIds`, and
    /// genres, studios and tags for theirs (artists, which every music
    /// DTO shows, and images always come). Items loaded so are only shown,
    /// never saved.
    #[must_use]
    pub fn item_lists(&self) -> ItemLists {
        let wants = |fields: &[ItemFields]| fields.iter().any(|field| self.contains_field(*field));
        ItemLists {
            provider_ids: wants(&[ItemFields::ProviderIds]),
            genres_studios_tags: wants(&[
                ItemFields::Genres,
                ItemFields::Studios,
                ItemFields::Tags,
            ]),
            people: wants(&[ItemFields::People]),
        }
    }

    /// The lists of the related items a page's DTOs read
    /// ([`RelatedItems`](crate::RelatedItems)): names and images, and a
    /// series' studios for `SeriesStudio`.
    #[must_use]
    pub fn related_item_lists(&self) -> ItemLists {
        ItemLists {
            genres_studios_tags: self.contains_field(ItemFields::SeriesStudio),
            ..ItemLists::BASIC
        }
    }

    /// How many images of `image_type` to list (0 when images are off).
    #[must_use]
    pub fn image_limit(&self, image_type: ImageType) -> i32 {
        if self.enable_images && self.image_types.contains(&image_type) {
            self.image_type_limit
        } else {
            0
        }
    }

    /// `AddClientFields`: Kodi-like clients always get recursive item
    /// counts, and those and some TV clients child counts.
    fn add_client_fields(&mut self, client: Option<&str>) {
        let Some(client) = client.filter(|client| !client.is_empty()) else {
            return;
        };
        let lower = client.to_lowercase();
        let named = |names: &[&str]| names.iter().any(|name| lower.contains(name));
        let media_center = ["kodi", "wmc", "media center", "classic"];
        if named(&media_center) {
            self.add_field(ItemFields::RecursiveItemCount);
        }
        if named(&media_center) || named(&["roku", "samsung", "androidtv"]) {
            self.add_field(ItemFields::ChildCount);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(query: &str, client: Option<&str>) -> DtoOptions {
        DtoOptions::from_query(&QueryParams::from_query(query), client).expect("valid")
    }

    #[test]
    fn all_fields_leaves_out_two() {
        let all = DtoOptions::all_fields(None);
        assert_eq!(all.fields.len(), ItemFields::ALL.len() - 2);
        assert!(
            all.contains_field(ItemFields::Overview),
            "an ordinary field"
        );
        assert!(!all.contains_field(ItemFields::SeasonUserData), "excluded");
        assert!(!all.contains_field(ItemFields::RefreshState), "excluded");
        assert!(all.enable_user_data && all.enable_images, "both on");
    }

    #[test]
    fn defaults_and_request_values() {
        let defaults = options("", None);
        assert!(defaults.fields.is_empty(), "only requested fields");
        assert_eq!(defaults.image_limit(ImageType::Backdrop), i32::MAX);
        assert!(defaults.enable_user_data, "user data on");
        let asked = options(
            "fields=Overview,Bogus,Genres&EnableImages=false&imageTypeLimit=1&enableImageTypes=Primary",
            None,
        );
        assert_eq!(asked.fields, [ItemFields::Overview, ItemFields::Genres]);
        assert_eq!(asked.image_limit(ImageType::Primary), 0, "images off");
        let limited = options("imageTypeLimit=1&enableImageTypes=Primary", None);
        assert_eq!(limited.image_limit(ImageType::Primary), 1);
        assert_eq!(limited.image_limit(ImageType::Backdrop), 0, "not enabled");
        assert!(
            DtoOptions::from_query(&QueryParams::from_query("enableImages=maybe"), None).is_err(),
            "a bad bool is a 400"
        );
    }

    #[test]
    fn kodi_and_tv_clients_get_counts() {
        let kodi = options("", Some("Kodi"));
        assert_eq!(
            kodi.fields,
            [ItemFields::RecursiveItemCount, ItemFields::ChildCount]
        );
        let roku = options("fields=ChildCount", Some("Roku"));
        assert_eq!(roku.fields, [ItemFields::ChildCount], "not added twice");
        assert!(options("", Some("Jellyfin Web")).fields.is_empty(), "web");
    }
}
