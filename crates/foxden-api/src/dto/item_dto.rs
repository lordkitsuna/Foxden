//! `BaseItemDto` for a stored item (`GetBaseItemDtoInternal`,
//! `AttachBasicFields`): what every DTO shows, then the requested fields
//! ([`dto_fields`](crate::dto::dto_fields)). Images, user data and counts come
//! with the rest of the DTO builder (P8.2a2-a3, Phase 9).

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::UserDetails;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::ExtraType;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::enums::LocationType;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;

use crate::DtoOptions;
use crate::MediaBatch;
use crate::RelatedItems;
use crate::UserDataBatch;
use crate::dto::dto_fields;
use crate::dto::dto_fields::FieldSettings;
use crate::dto::image_tags;
use crate::items::item_access;

/// What every DTO of one response shares.
#[derive(Debug, Clone)]
pub struct DtoContext<'a> {
    pub options: &'a DtoOptions,
    /// The server's id (`ServerId`).
    pub server_id: &'a str,
    /// Libraries' collection types, by CollectionFolder id.
    pub collection_types: &'a HashMap<ItemId, CollectionType>,
    /// Server settings some fields depend on.
    pub fields: FieldSettings<'a>,
    /// The page's related items.
    pub related: &'a RelatedItems,
    /// The user the DTOs are for, and their data for the page.
    pub user: Option<&'a UserDataBatch<'a>>,
    /// The page's stored media, when a media field is asked for.
    pub media: Option<&'a MediaBatch>,
}

/// The always-present parts of `item`'s DTO.
#[must_use]
pub fn base_item_dto(item: &Item, context: &DtoContext<'_>) -> BaseItemDto {
    let options = context.options;
    let mut dto = BaseItemDto {
        id: JfGuid::from(item.id.as_uuid()),
        server_id: Some(context.server_id.to_owned()),
        name: Some(item.names.name.clone()),
        r#type: client_type(item.kind),
        is_folder: is_folder(item),
        media_type: media_type(item),
        location_type: Some(location_type(item)),
        container: item.file.as_ref().and_then(|file| file.container.clone()),
        end_date: item.dates.end_date.map(JfDateTime::from),
        premiere_date: item.dates.premiere_date.map(JfDateTime::from),
        production_year: item.dates.production_year,
        index_number: item.index_number,
        parent_index_number: item.parent_index_number,
        run_time_ticks: item.run_time_ticks,
        official_rating: item.ratings.official_rating.clone(),
        critic_rating: item.ratings.critic_rating,
        community_rating: item.ratings.community_rating.filter(|rating| *rating > 0.0),
        collection_type: context.collection_types.get(&item.id).copied(),
        ..BaseItemDto::default()
    };
    // -18 LUFS is the reference, as in ReplayGain 2.0.
    dto.normalization_gain = item.lufs.map(|lufs| -18.0 - lufs).or(item
        .audio
        .as_ref()
        .and_then(|audio| audio.normalization_gain));
    if item.kind == ItemKind::Audio {
        dto.album = item.audio.as_ref().and_then(|audio| audio.album.clone());
        // `DtoService`: every track says whether it has a lyrics stream.
        dto.has_lyrics = Some(item.audio.as_ref().is_some_and(|audio| audio.has_lyrics));
        dto.extra_type = item
            .extra_type
            .and_then(|extra| extra.as_str().parse::<ExtraType>().ok());
    }
    dto_fields::add_item_fields(&mut dto, item, options, &context.fields);
    context.related.add_fields(&mut dto, item, options);
    image_tags::add_image_fields(&mut dto, item, options, context.related);
    let user: Option<&UserDetails> = context.user.map(UserDataBatch::user);
    if let Some(batch) = context.user {
        batch.add_fields(&mut dto, item, options);
    }
    if let Some(media) = context.media {
        media.add_fields(&mut dto, item, options, user);
    }
    if options.contains_field(ItemFields::CanDelete) {
        let may_delete = match context.user {
            Some(batch) if item.kind == ItemKind::Playlist => batch.may_delete_playlist(item.id),
            _ => item_access::can_delete(item, user),
        };
        dto.can_delete = Some(may_delete);
    }
    if options.contains_field(ItemFields::CanDownload) {
        dto.can_download = Some(item_access::can_download(item, user));
    }
    dto
}

/// The API kind of an item kind (same names).
///
/// # Panics
/// Never: every `ItemKind` name is a `BaseItemKind` (checked by a test).
#[must_use]
pub fn base_item_kind(kind: ItemKind) -> BaseItemKind {
    kind.as_str()
        .parse()
        .expect("ItemKind names are BaseItemKind names")
}

/// The type sent for an item (`GetClientTypeName`): the playlists folder
/// is a `ManualPlaylistsFolder`, every other kind its own name.
#[must_use]
pub fn client_type(kind: ItemKind) -> BaseItemKind {
    if kind == ItemKind::PlaylistsFolder {
        BaseItemKind::ManualPlaylistsFolder
    } else {
        base_item_kind(kind)
    }
}

/// True for folders, false for playable items (`IHasMediaSources`),
/// absent otherwise.
fn is_folder(item: &Item) -> Option<bool> {
    if item.is_folder {
        return Some(true);
    }
    let playable = matches!(
        item.kind,
        ItemKind::Video
            | ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::MusicVideo
            | ItemKind::Trailer
            | ItemKind::Audio
            | ItemKind::AudioBook
            | ItemKind::LiveTvChannel
    );
    playable.then_some(false)
}

fn media_type(item: &Item) -> MediaType {
    item.media_type
        .and_then(|media_type| media_type.as_str().parse::<MediaType>().ok())
        .unwrap_or(MediaType::Unknown)
}

/// `BaseItem.LocationType`: no path is virtual, a URL remote.
fn location_type(item: &Item) -> LocationType {
    match item.path.as_deref() {
        None | Some("") => LocationType::Virtual,
        Some(path) if path.contains("://") && !path.starts_with("file://") => LocationType::Remote,
        Some(_) => LocationType::FileSystem,
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::PathCase;

    use super::*;
    use crate::QueryParams;

    #[test]
    fn every_item_kind_is_a_base_item_kind() {
        for kind in ItemKind::ALL {
            assert_eq!(base_item_kind(*kind).as_str(), kind.as_str());
        }
    }

    #[test]
    fn a_movie_has_the_basic_fields() {
        let id = ItemId::from_key(ItemKind::Movie, "/m/Heat.mkv", "/c", PathCase::Sensitive)
            .expect("movie");
        let mut movie = Item::new(id, ItemKind::Movie, "Heat");
        movie.path = Some("/m/Heat.mkv".to_owned());
        movie.media_type = Some(foxden_core::MediaType::Video);
        movie.ratings.community_rating = Some(0.0);
        movie.dates.production_year = Some(1995);
        let options = DtoOptions::from_query(&QueryParams::from_query(""), None).expect("ok");
        let context = DtoContext {
            options: &options,
            server_id: "abc",
            collection_types: &HashMap::new(),
            fields: FieldSettings {
                data_dir: std::path::Path::new("/data"),
                by_name_case: PathCase::Insensitive,
                path_substitutions: &[],
            },
            related: &RelatedItems::default(),
            user: None,
            media: None,
        };
        let json = serde_json::to_value(base_item_dto(&movie, &context)).expect("json");
        assert_eq!(json["Type"], "Movie");
        assert_eq!(json["IsFolder"], false);
        assert_eq!(json["MediaType"], "Video");
        assert_eq!(json["LocationType"], "FileSystem");
        assert_eq!(json["ServerId"], "abc");
        assert_eq!(json["ProductionYear"], 1995);
        assert_eq!(json["ImageTags"], serde_json::json!({}));
        assert_eq!(json["BackdropImageTags"], serde_json::json!([]));
        assert_eq!(json["ImageBlurHashes"], serde_json::json!({}));
        assert!(json.get("CommunityRating").is_none(), "0 is left out");
        assert!(json.get("Overview").is_none(), "not asked for");
    }
}
