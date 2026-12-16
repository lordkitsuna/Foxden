//! Where a card or link to an item leads: its details page, or for
//! folders without one (libraries, plain folders) the library listing of
//! its contents.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;

/// Whether `item` has a details page of its own.
pub fn has_details_page(item: &BaseItemDto) -> bool {
    item.is_folder != Some(true)
        || matches!(
            item.r#type,
            BaseItemKind::Series
                | BaseItemKind::Season
                | BaseItemKind::MusicAlbum
                | BaseItemKind::MusicArtist
                | BaseItemKind::BoxSet
                | BaseItemKind::Playlist
        )
}

/// The client path (relative to `<base href>`) that shows `item`.
pub fn href(item: &BaseItemDto) -> String {
    if has_details_page(item) {
        format!("web/item/{}", item.id)
    } else {
        format!("web/library/{}", item.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_and_seasons_have_pages_other_folders_list() {
        let mut item = BaseItemDto {
            r#type: BaseItemKind::Series,
            is_folder: Some(true),
            ..BaseItemDto::default()
        };
        assert!(href(&item).starts_with("web/item/"), "series");
        item.r#type = BaseItemKind::Folder;
        assert!(href(&item).starts_with("web/library/"), "folder");
        item.r#type = BaseItemKind::Movie;
        item.is_folder = Some(false);
        assert!(href(&item).starts_with("web/item/"), "movie");
    }
}
