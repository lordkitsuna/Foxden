//! `SearchController` with `SearchEngine`: `GET /Search/Hints`, items and
//! by-name items (people, genres, studios, artists) matching a term.

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::UsedBy;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::SearchHint;
use foxden_model::generated::objects::SearchHintResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::RelatedItems;
use crate::dto::image_tags;
use crate::dto::item_dto;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The search route.
pub const SEARCH_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Search/Hints",
    endpoint: |filter| routing::on(filter, get_search_hints),
}];

/// Which kinds a search covers.
struct Kinds {
    include: Vec<ItemKind>,
    exclude: Vec<ItemKind>,
    media_types: Vec<MediaType>,
}

/// `GET /Search/Hints` (`GetSearchHints`): matches by sort name (best
/// matches first, as `/Items?searchTerm=` sorts them), paged.
async fn get_search_hints(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let term = params.required("searchTerm")?.trim().to_owned();
    if term.is_empty() {
        return Err(ApiError::Exception(axum::http::StatusCode::BAD_REQUEST));
    }
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let kinds = search_kinds(&params)?;
    let parent = items_request::optional_guid(&params, "parentId")?.map(ItemId::from_uuid);
    let parent = item_list::ancestor_id(&state, user.as_ref(), parent).await?;
    let start_index = params.optional::<i32>("startIndex")?;
    let limit = params.optional::<i32>("limit")?;
    let mut query = ItemQuery {
        user_id: user.as_ref().map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
        search_term: Some(foxden_core::remove_diacritics(&term)),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        start_index: items_request::page_start(start_index),
        limit: items_request::page_limit(limit),
        // A hint shows no genres, studios, tags, people or provider ids.
        lists: ItemLists::BASIC,
        ..ItemQuery::default()
    };
    if kinds.include == [ItemKind::MusicArtist] {
        // `GetAllArtists`: artists credited by the items the user may see.
        query.include_kinds = vec![ItemKind::MusicArtist];
        query.used_by = Some(UsedBy {
            items: Box::new(ItemQuery {
                user_id: query.user_id,
                restrictions: query.restrictions.take(),
                ancestor_ids: parent.into_iter().collect(),
                ..ItemQuery::default()
            }),
            value_kinds: vec!["Artist".to_owned(), "AlbumArtist".to_owned()],
        });
    } else {
        query.include_kinds = kinds.include;
        query.exclude_kinds = kinds.exclude;
        query.media_types = kinds.media_types;
        query.parent = parent.map(ParentFilter::Descendants);
        query.include_by_name = parent.is_none();
    }
    let page = state.database.items().query(&query).await?;
    // The series' and albums' names, and the ancestors whose thumb or
    // backdrop a hint without its own shows.
    let related_options = DtoOptions {
        enable_images: true,
        enable_user_data: false,
        ..DtoOptions::default()
    };
    let related = RelatedItems::load(&state.database, &page.items, &related_options).await?;
    let hints = page
        .items
        .iter()
        .map(|item| search_hint(item, &related))
        .collect();
    let total = page
        .total_record_count
        .and_then(|total| i32::try_from(total).ok())
        .unwrap_or(0);
    negotiation.json(&SearchHintResult {
        search_hints: hints,
        total_record_count: total,
    })
}

/// `SearchEngine.GetSearchHints`' kind lists: by-name kinds are searched
/// unless their `include*` flag is off or other kinds are asked for; with
/// `includeMedia=false` only they are; years, folders and libraries
/// never. Asking for kinds drops the exclusions and media types.
fn search_kinds(params: &QueryParams) -> Result<Kinds, ApiError> {
    let flag =
        |name: &str| -> Result<bool, ApiError> { Ok(params.optional_bool(name)?.unwrap_or(true)) };
    let include_media = flag("includeMedia")?;
    let asked: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let mut include = items_request::kinds(&asked);
    let mut exclude = items_request::kinds(&params.comma_list("excludeItemTypes"));
    exclude.extend([ItemKind::Year, ItemKind::Folder]);
    let groups: [(&str, &[ItemKind]); 4] = [
        ("includeGenres", &[ItemKind::Genre, ItemKind::MusicGenre]),
        ("includePeople", &[ItemKind::Person]),
        ("includeStudios", &[ItemKind::Studio]),
        ("includeArtists", &[ItemKind::MusicArtist]),
    ];
    let asked_before = include.clone();
    for (name, group) in groups {
        let wanted = flag(name)? && (asked_before.is_empty() || asked_before.contains(&group[0]));
        let target = if wanted { &mut include } else { &mut exclude };
        if wanted && include_media {
            continue;
        }
        for kind in group {
            if !target.contains(kind) {
                target.push(*kind);
            }
        }
    }
    exclude.push(ItemKind::CollectionFolder);
    let mut media_types: Vec<MediaType> = params
        .comma_list::<String>("mediaTypes")
        .iter()
        .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
        .collect();
    if !include.is_empty() {
        exclude.clear();
        media_types.clear();
    }
    Ok(Kinds {
        include,
        exclude,
        media_types,
    })
}

/// `GetSearchHintResult`: the item's hint.
fn search_hint(item: &Item, related: &RelatedItems) -> SearchHint {
    let id = JfGuid::from(item.id.as_uuid());
    let mut hint = SearchHint {
        id,
        item_id: id,
        name: item.names.name.clone(),
        index_number: item.index_number,
        parent_index_number: item.parent_index_number,
        r#type: item_dto::client_type(item.kind),
        media_type: item
            .media_type
            .and_then(|media_type| media_type.as_str().parse().ok())
            .unwrap_or_default(),
        run_time_ticks: item.run_time_ticks,
        production_year: item.dates.production_year,
        end_date: item.dates.end_date.map(JfDateTime::from),
        is_folder: item.is_folder.then_some(true),
        ..SearchHint::default()
    };
    add_images(&mut hint, item, related);
    match item.kind {
        ItemKind::Episode | ItemKind::Season => {
            hint.series = item
                .links
                .series_id
                .and_then(|id| related.item(id))
                .map(|series| series.names.name.clone());
        }
        ItemKind::Series => {
            hint.status = item
                .series
                .as_ref()
                .and_then(|series| series.status)
                .map(|status| status.as_str().to_owned());
        }
        ItemKind::MusicAlbum => {
            hint.artists.clone_from(&item.values.artists);
            hint.album_artist = item.values.album_artists.first().cloned();
        }
        ItemKind::Audio => {
            hint.album_artist = item.values.album_artists.first().cloned();
            hint.artists.clone_from(&item.values.artists);
            let album = item
                .links
                .parent_id
                .and_then(|id| related.item(id))
                .filter(|parent| parent.kind == ItemKind::MusicAlbum);
            match album {
                Some(album) => {
                    hint.album = Some(album.names.name.clone());
                    hint.album_id = Some(JfGuid::from(album.id.as_uuid()));
                }
                None => {
                    hint.album = item.audio.as_ref().and_then(|audio| audio.album.clone());
                }
            }
        }
        _ => {}
    }
    hint
}

/// The hint's primary image (with its aspect ratio), and its thumb and
/// backdrop: the item's own, else (`SetThumbImageInfo`,
/// `SetBackdropImageInfo`) an episode's series' thumb, else the nearest
/// ancestor's.
fn add_images(hint: &mut SearchHint, item: &Item, related: &RelatedItems) {
    if let Some(primary) = first_image(item, ImageType::Primary) {
        hint.primary_image_tag = Some(image_tags::image_tag(item, primary));
        hint.primary_image_aspect_ratio = image_tags::primary_image_aspect_ratio(item);
    }
    let series = item
        .links
        .series_id
        .filter(|_| item.kind == ItemKind::Episode)
        .and_then(|id| related.item(id))
        .filter(|series| first_image(series, ImageType::Thumb).is_some());
    let thumb_owner = Some(item)
        .filter(|item| first_image(item, ImageType::Thumb).is_some())
        .or(series)
        .or_else(|| ancestor_with(item, related, ImageType::Thumb));
    if let Some(owner) = thumb_owner
        && let Some(thumb) = first_image(owner, ImageType::Thumb)
    {
        hint.thumb_image_tag = Some(image_tags::image_tag(owner, thumb));
        hint.thumb_image_item_id = Some(owner.id.as_uuid().simple().to_string());
    }
    let backdrop_owner = Some(item)
        .filter(|item| first_image(item, ImageType::Backdrop).is_some())
        .or_else(|| ancestor_with(item, related, ImageType::Backdrop));
    if let Some(owner) = backdrop_owner
        && let Some(backdrop) = first_image(owner, ImageType::Backdrop)
    {
        hint.backdrop_image_tag = Some(image_tags::image_tag(owner, backdrop));
        hint.backdrop_image_item_id = Some(owner.id.as_uuid().simple().to_string());
    }
}

/// The item's first image of `kind`.
fn first_image(item: &Item, kind: ImageType) -> Option<&ItemImage> {
    item.images.iter().find(|image| image.kind == kind)
}

/// `GetParentWithImage`: the nearest loaded ancestor (by parent links)
/// with an image of `kind`.
fn ancestor_with<'related>(
    item: &Item,
    related: &'related RelatedItems,
    kind: ImageType,
) -> Option<&'related Item> {
    let mut next = item.links.parent_id;
    // Parent links form no cycle; the bound only guards a broken store.
    for _ in 0..64 {
        let parent = related.item(next?)?;
        if first_image(parent, kind).is_some() {
            return Some(parent);
        }
        next = parent.links.parent_id;
    }
    None
}
