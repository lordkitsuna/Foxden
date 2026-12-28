//! `ItemsRequest`: the query string of `GET /Items` (ItemsController
//! `GetItems`) read into an `ItemQuery`'s filters, sort and paging.

use foxden_core::ImageType;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PersonKind;
use foxden_core::SeriesStatus;
use foxden_core::parental_rating;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::PresenceFilters;
use foxden_db::RatingFilters;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::ValueFilters;
use foxden_db::VideoFilters;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::ItemFilter;
use foxden_model::generated::enums::ItemSortBy;
use foxden_model::generated::enums::LocationType;
use foxden_model::generated::enums::SortOrder;
use uuid::Uuid;

use crate::ApiError;
use crate::QueryParams;

/// The parts of a `GET /Items` request the controller decides on, and
/// the query its filters make.
#[derive(Debug, Clone)]
pub struct ItemsRequest {
    pub user_id: Option<Uuid>,
    pub parent_id: Option<Uuid>,
    pub recursive: bool,
    /// `startIndex` as sent (echoed in the result).
    pub start_index: Option<i32>,
    /// Filters, sort and paging; no parent, user or restrictions yet.
    pub query: ItemQuery,
    /// `collapseBoxSetItems`: hide movies and series behind their
    /// collections (`None`: as the server's grouping settings say).
    pub collapse_box_set_items: Option<bool>,
    /// `adjacentTo`: only this item and its neighbours in the result's
    /// order.
    pub adjacent_to: Option<Uuid>,
}

impl ItemsRequest {
    /// Reads the request; `server_country` scores `minOfficialRating` and
    /// `maxOfficialRating`.
    ///
    /// # Errors
    /// A scalar parameter does not parse (400).
    pub fn from_query(params: &QueryParams, server_country: &str) -> Result<Self, ApiError> {
        let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
        // Jellyfin lists collections wherever they are.
        let boxsets_only = include == [BaseItemKind::BoxSet];
        let start_index = params.optional::<i32>("startIndex")?;
        let mut query = ItemQuery {
            include_kinds: kinds(&include),
            exclude_kinds: kinds(&params.comma_list("excludeItemTypes")),
            ids: guids(params, "ids"),
            exclude_ids: guids(params, "excludeItemIds"),
            start_index: page_start(start_index),
            limit: page_limit(params.optional("limit")?),
            total_count: match params.optional_bool("enableTotalRecordCount")? {
                Some(false) => TotalCount::Skip,
                _ => TotalCount::Include,
            },
            sort: sort_specs(params),
            ..ItemQuery::default()
        };
        read_flags(params, &mut query)?;
        read_dates_and_names(params, &mut query)?;
        query.values = value_filters(params);
        query.ratings = rating_filters(params, server_country)?;
        query.presence = presence_filters(params)?;
        query.video = video_filters(params)?;
        apply_item_filters(&params.comma_list("filters"), &mut query);
        apply_default_sort(&mut query);
        Ok(Self {
            // `GetUserId` treats the empty GUID as absent.
            user_id: optional_guid(params, "userId")?.filter(|id| !id.is_nil()),
            parent_id: if boxsets_only {
                None
            } else {
                optional_guid(params, "parentId")?
            },
            recursive: params.optional_bool("recursive")?.unwrap_or(false),
            start_index,
            collapse_box_set_items: params.optional_bool("collapseBoxSetItems")?,
            adjacent_to: optional_guid(params, "adjacentTo")?.filter(|id| !id.is_nil()),
            query,
        })
    }
}

/// Yes/no filters and numbers.
fn read_flags(params: &QueryParams, query: &mut ItemQuery) -> Result<(), ApiError> {
    query.is_played = params.optional_bool("isPlayed")?;
    query.is_favorite = params.optional_bool("isFavorite")?;
    query.is_locked = params.optional_bool("isLocked")?;
    query.is_unaired = params.optional_bool("isUnaired")?;
    query.index_number = params.optional("indexNumber")?;
    query.parent_index_number = params.optional("parentIndexNumber")?;
    query.years = params.comma_list("years");
    query.media_types = params
        .comma_list::<String>("mediaTypes")
        .iter()
        .filter_map(|name| named(MediaType::ALL, name, |kind| kind.as_str()))
        .collect();
    query.image_types = params
        .comma_list::<String>("imageTypes")
        .iter()
        .filter_map(|name| named(ImageType::ALL, name, |kind| kind.as_str()))
        .collect();
    query.series_statuses = params
        .comma_list::<String>("seriesStatus")
        .iter()
        .filter_map(|name| named(SeriesStatus::ALL, name, |status| status.as_str()))
        .collect();
    // `IsVirtualItem ?? IsMissing`; a location list of 1-3 types decides
    // whether virtual items are wanted.
    let is_missing = params.optional_bool("isMissing")?;
    let exclude: Vec<LocationType> = params.comma_list("excludeLocationTypes");
    let include: Vec<LocationType> = params.comma_list("locationTypes");
    let mut is_virtual = None;
    if exclude.contains(&LocationType::Virtual) {
        is_virtual = Some(false);
    }
    if (1..4).contains(&include.len()) {
        is_virtual = Some(include.contains(&LocationType::Virtual));
    }
    query.is_virtual = is_virtual.or(is_missing);
    Ok(())
}

/// Dates, search and name ranges.
fn read_dates_and_names(params: &QueryParams, query: &mut ItemQuery) -> Result<(), ApiError> {
    let date = |name: &str| -> Result<_, ApiError> {
        Ok(params
            .optional::<JfDateTime>(name)?
            .map(JfDateTime::into_datetime))
    };
    query.min_premiere_date = date("minPremiereDate")?;
    query.max_premiere_date = date("maxPremiereDate")?;
    // Jellyfin compares both with the item's save date.
    query.min_date_last_saved = date("minDateLastSaved")?.max(date("minDateLastSavedForUser")?);
    query.search_term = params.get("searchTerm").map(str::to_owned);
    query.name_starts_with = params.get("nameStartsWith").map(str::to_owned);
    query.name_starts_with_or_greater = params.get("nameStartsWithOrGreater").map(str::to_owned);
    query.name_less_than = params.get("nameLessThan").map(str::to_owned);
    Ok(())
}

/// The value filters. As in Jellyfin's `GetItems` (and `GetArtists`),
/// `studios`, `artists` and `albums` given by name replace `studioIds`,
/// `artistIds` and `albumIds`: the ids are dropped, not ANDed.
pub(crate) fn value_filters(params: &QueryParams) -> ValueFilters {
    let names_or_ids = |names: &str, ids: &str| {
        let names: Vec<String> = params.pipe_list(names);
        let ids = if names.is_empty() {
            guids(params, ids)
        } else {
            Vec::new()
        };
        (names, ids)
    };
    let (studios, studio_ids) = names_or_ids("studios", "studioIds");
    let (artists, artist_ids) = names_or_ids("artists", "artistIds");
    let (albums, album_ids) = names_or_ids("albums", "albumIds");
    ValueFilters {
        genres: params.pipe_list("genres"),
        genre_ids: guids(params, "genreIds"),
        tags: params.pipe_list("tags"),
        studios,
        studio_ids,
        artists,
        artist_ids,
        album_artist_ids: guids(params, "albumArtistIds"),
        contributing_artist_ids: guids(params, "contributingArtistIds"),
        exclude_artist_ids: guids(params, "excludeArtistIds"),
        albums,
        album_ids,
        person_ids: guids(params, "personIds")
            .into_iter()
            .map(|id| id.as_uuid())
            .collect(),
        person: params.get("person").map(str::to_owned),
        person_kinds: params
            .comma_list::<String>("personTypes")
            .iter()
            .filter_map(|name| named(PersonKind::ALL, name, |kind| kind.as_str()))
            .collect(),
    }
}

pub(crate) fn rating_filters(
    params: &QueryParams,
    server_country: &str,
) -> Result<RatingFilters, ApiError> {
    let score = |name: &str| {
        params
            .get(name)
            .filter(|rating| !rating.trim().is_empty())
            .and_then(|rating| parental_rating::score(rating, None, server_country))
    };
    Ok(RatingFilters {
        min_community_rating: params.optional("minCommunityRating")?,
        min_critic_rating: params.optional("minCriticRating")?,
        official_ratings: params.pipe_list("officialRatings"),
        has_official_rating: params.optional_bool("hasOfficialRating")?,
        has_parental_rating: params.optional_bool("hasParentalRating")?,
        min_parental_rating: score("minOfficialRating"),
        max_parental_rating: score("maxOfficialRating"),
    })
}

fn presence_filters(params: &QueryParams) -> Result<PresenceFilters, ApiError> {
    Ok(PresenceFilters {
        has_overview: params.optional_bool("hasOverview")?,
        has_imdb_id: params.optional_bool("hasImdbId")?,
        has_tmdb_id: params.optional_bool("hasTmdbId")?,
        has_tvdb_id: params.optional_bool("hasTvdbId")?,
        has_trailer: params.optional_bool("hasTrailer")?,
        has_special_feature: params.optional_bool("hasSpecialFeature")?,
        has_theme_song: params.optional_bool("hasThemeSong")?,
        has_theme_video: params.optional_bool("hasThemeVideo")?,
        // Not a Jellyfin parameter.
        has_any_provider_id: None,
    })
}

fn video_filters(params: &QueryParams) -> Result<VideoFilters, ApiError> {
    Ok(VideoFilters {
        is_hd: params.optional_bool("isHd")?,
        is_4k: params.optional_bool("is4K")?,
        min_width: params.optional("minWidth")?,
        max_width: params.optional("maxWidth")?,
        min_height: params.optional("minHeight")?,
        max_height: params.optional("maxHeight")?,
        has_subtitles: params.optional_bool("hasSubtitles")?,
        video_types: params.comma_list("videoTypes"),
        is_3d: params.optional_bool("is3D")?,
        is_placeholder: params.optional_bool("isPlaceHolder")?,
    })
}

/// The `filters` list, applied in order as the controller does.
fn apply_item_filters(filters: &[ItemFilter], query: &mut ItemQuery) {
    for filter in filters {
        match filter {
            ItemFilter::Dislikes => query.is_liked = Some(false),
            ItemFilter::Likes => query.is_liked = Some(true),
            ItemFilter::IsFavorite => query.is_favorite = Some(true),
            ItemFilter::IsFavoriteOrLikes => query.is_favorite_or_liked = Some(true),
            ItemFilter::IsFolder => query.is_folder = Some(true),
            ItemFilter::IsNotFolder => query.is_folder = Some(false),
            ItemFilter::IsPlayed => query.is_played = Some(true),
            ItemFilter::IsUnplayed => query.is_played = Some(false),
            ItemFilter::IsResumable => query.is_resumable = Some(true),
        }
    }
}

/// With no sort asked for, an artist's albums come newest first.
fn apply_default_sort(query: &mut ItemQuery) {
    let by_artist = !query.values.artist_ids.is_empty() || !query.values.artists.is_empty();
    if query.sort.is_empty() && by_artist && query.include_kinds == [ItemKind::MusicAlbum] {
        query.sort = vec![
            SortSpec {
                field: ItemSortField::ProductionYear,
                direction: SortDirection::Descending,
            },
            SortSpec {
                field: ItemSortField::SortName,
                direction: SortDirection::Ascending,
            },
        ];
    }
}

/// `RequestHelpers.GetOrderBy`: each key with its order, or the first
/// order (ascending when none) for keys without one.
pub(crate) fn sort_specs(params: &QueryParams) -> Vec<SortSpec> {
    let keys: Vec<ItemSortBy> = params.comma_list("sortBy");
    let orders: Vec<SortOrder> = params.comma_list("sortOrder");
    let direction = |order: SortOrder| match order {
        SortOrder::Ascending => SortDirection::Ascending,
        SortOrder::Descending => SortDirection::Descending,
    };
    let fallback = orders
        .first()
        .copied()
        .map_or(SortDirection::Ascending, direction);
    let mut specs = Vec::with_capacity(keys.len());
    for (index, key) in keys.iter().enumerate() {
        specs.push(SortSpec {
            field: sort_field(*key),
            direction: orders.get(index).copied().map_or(fallback, direction),
        });
    }
    specs
}

/// `BoxSet.Sort`: the sort a collection's `DisplayOrder` gives its items
/// (`Enum.TryParse`, so exact case; a missing or unknown name is
/// `PremiereDate`), or `None` for `Default`: the order they were added in.
pub(crate) fn display_order_sort(display_order: Option<&str>) -> Option<ItemSortField> {
    let key = ItemSortBy::ALL
        .iter()
        .copied()
        .find(|key| Some(key.as_str()) == display_order)
        .unwrap_or(ItemSortBy::PremiereDate);
    if key == ItemSortBy::Default {
        return None;
    }
    Some(sort_field(key))
}

/// Jellyfin's `OrderMapper`: keys it has no column for sort by sort name.
fn sort_field(key: ItemSortBy) -> ItemSortField {
    match key {
        ItemSortBy::Album => ItemSortField::Album,
        ItemSortBy::AlbumArtist => ItemSortField::AlbumArtist,
        ItemSortBy::Artist => ItemSortField::Artist,
        ItemSortBy::Studio => ItemSortField::Studio,
        ItemSortBy::DateCreated => ItemSortField::DateCreated,
        ItemSortBy::OfficialRating => ItemSortField::OfficialRating,
        ItemSortBy::DatePlayed => ItemSortField::DatePlayed,
        ItemSortBy::PremiereDate => ItemSortField::PremiereDate,
        ItemSortBy::StartDate => ItemSortField::StartDate,
        ItemSortBy::Name => ItemSortField::Name,
        ItemSortBy::Random => ItemSortField::Random,
        ItemSortBy::Runtime => ItemSortField::Runtime,
        ItemSortBy::CommunityRating => ItemSortField::CommunityRating,
        ItemSortBy::ProductionYear => ItemSortField::ProductionYear,
        ItemSortBy::PlayCount => ItemSortField::PlayCount,
        ItemSortBy::CriticRating => ItemSortField::CriticRating,
        ItemSortBy::IsFolder => ItemSortField::IsFolder,
        ItemSortBy::IsUnplayed => ItemSortField::IsUnplayed,
        ItemSortBy::IsPlayed => ItemSortField::IsPlayed,
        ItemSortBy::SeriesSortName => ItemSortField::SeriesSortName,
        ItemSortBy::VideoBitRate => ItemSortField::VideoBitRate,
        ItemSortBy::IsFavoriteOrLiked => ItemSortField::IsFavoriteOrLiked,
        ItemSortBy::DateLastContentAdded => ItemSortField::DateLastContentAdded,
        ItemSortBy::ParentIndexNumber => ItemSortField::ParentIndexNumber,
        ItemSortBy::IndexNumber => ItemSortField::IndexNumber,
        _ => ItemSortField::SortName,
    }
}

pub(crate) fn kinds(kinds: &[BaseItemKind]) -> Vec<ItemKind> {
    kinds
        .iter()
        .filter_map(|kind| kind.as_str().parse::<ItemKind>().ok())
        .collect()
}

/// The value of `values` named `name`, ignoring case (MVC enum binding).
pub(crate) fn named<T: Copy>(values: &[T], name: &str, as_str: fn(T) -> &'static str) -> Option<T> {
    values
        .iter()
        .copied()
        .find(|value| as_str(*value).eq_ignore_ascii_case(name))
}

pub(crate) fn guids(params: &QueryParams, name: &str) -> Vec<ItemId> {
    params
        .comma_list::<JfGuid>(name)
        .into_iter()
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect()
}

/// `startIndex` as the item queries take it: a negative one is 0.
#[must_use]
pub fn page_start(start_index: Option<i32>) -> u32 {
    start_index.map_or(0, |index| u32::try_from(index).unwrap_or(0))
}

/// `limit` as the item queries take it: a negative one takes nothing,
/// as 0 does.
#[must_use]
pub fn page_limit(limit: Option<i32>) -> Option<u32> {
    limit.map(|limit| u32::try_from(limit).unwrap_or(0))
}

/// `Skip(startIndex).Take(limit)` on a list built in memory, with the
/// rules of [`page_start`] and [`page_limit`].
#[must_use]
pub fn page<T>(mut items: Vec<T>, start_index: Option<i32>, limit: Option<i32>) -> Vec<T> {
    let start = usize::try_from(page_start(start_index)).unwrap_or(usize::MAX);
    items.drain(..start.min(items.len()));
    if let Some(limit) = page_limit(limit) {
        items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    }
    items
}

/// A `Guid?` parameter.
pub(crate) fn optional_guid(params: &QueryParams, name: &str) -> Result<Option<Uuid>, ApiError> {
    Ok(params.optional::<JfGuid>(name)?.map(JfGuid::into_uuid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_skip_then_take() {
        let numbers = || (0..10).collect::<Vec<i32>>();
        assert_eq!(page(numbers(), Some(2), Some(3)), [2, 3, 4]);
        assert_eq!(page(numbers(), None, None), numbers());
        assert_eq!(page(numbers(), Some(8), Some(5)), [8, 9], "past the end");
        assert_eq!(page(numbers(), Some(20), None), [0; 0]);
        assert_eq!(
            page(numbers(), Some(-4), Some(2)),
            [0, 1],
            "a negative start is 0"
        );
        assert_eq!(
            page(numbers(), None, Some(-1)),
            [0; 0],
            "a negative limit takes none"
        );
        assert_eq!((page_start(Some(-1)), page_limit(Some(-1))), (0, Some(0)));
    }

    #[test]
    fn display_orders_sort_as_jellyfin_parses_them() {
        assert_eq!(
            display_order_sort(Some("SortName")),
            Some(ItemSortField::SortName)
        );
        assert_eq!(display_order_sort(Some("Default")), None, "added order");
        for unknown in [None, Some("sortname"), Some("Nonsense")] {
            assert_eq!(
                display_order_sort(unknown),
                Some(ItemSortField::PremiereDate),
                "{unknown:?}: Enum.TryParse fails"
            );
        }
    }

    fn request(query: &str) -> ItemsRequest {
        ItemsRequest::from_query(&QueryParams::from_query(query), "US").expect("valid")
    }

    #[test]
    fn filters_apply_in_order() {
        let query = request("filters=IsPlayed,IsUnplayed,Likes,IsFavoriteOrLikes,IsNotFolder,IsResumable,IsFavorite").query;
        assert_eq!(query.is_played, Some(false), "the last one wins");
        assert_eq!(query.is_liked, Some(true));
        assert_eq!(query.is_favorite_or_liked, Some(true));
        assert_eq!(query.is_folder, Some(false));
        assert_eq!(query.is_resumable, Some(true));
        assert_eq!(query.is_favorite, Some(true));
        let dislikes = request("filters=Dislikes,IsFolder,IsPlayed").query;
        assert_eq!(dislikes.is_liked, Some(false));
        assert_eq!(dislikes.is_folder, Some(true));
        assert_eq!(dislikes.is_played, Some(true));
    }

    #[test]
    fn sort_orders_pair_with_keys() {
        let sort = request("sortBy=PremiereDate,SortName,AiredEpisodeOrder&sortOrder=Descending")
            .query
            .sort;
        let fields: Vec<ItemSortField> = sort.iter().map(|spec| spec.field).collect();
        assert_eq!(
            fields,
            [
                ItemSortField::PremiereDate,
                ItemSortField::SortName,
                ItemSortField::SortName
            ]
        );
        assert!(
            sort.iter()
                .all(|spec| spec.direction == SortDirection::Descending),
            "the first order for keys without one"
        );
        let mixed = request("sortBy=Name,Runtime&sortOrder=Descending,Ascending")
            .query
            .sort;
        assert_eq!(mixed[1].direction, SortDirection::Ascending);
        let albums = request("includeItemTypes=MusicAlbum&artists=Daft Punk")
            .query
            .sort;
        assert_eq!(
            albums[0].field,
            ItemSortField::ProductionYear,
            "newest albums first"
        );
    }

    #[test]
    fn locations_parents_users_and_ratings() {
        let virtual_only = request("locationTypes=Virtual&isMissing=false").query;
        assert_eq!(
            virtual_only.is_virtual,
            Some(true),
            "the location list wins"
        );
        let no_virtual = request("excludeLocationTypes=Virtual").query;
        assert_eq!(no_virtual.is_virtual, Some(false));
        let all = request("locationTypes=FileSystem,Remote,Virtual,Offline&isMissing=false").query;
        assert_eq!(all.is_virtual, Some(false), "all four: isMissing decides");
        let boxsets = request("includeItemTypes=BoxSet&parentId=0123456789abcdef0123456789abcdef");
        assert_eq!(boxsets.parent_id, None, "collections are listed anywhere");
        let nil = request("userId=00000000-0000-0000-0000-000000000000");
        assert_eq!(nil.user_id, None, "the empty GUID is no user");
        let rated = request("maxOfficialRating=PG-13&minOfficialRating=bogus")
            .query
            .ratings;
        assert_eq!(rated.max_parental_rating.map(|score| score.score), Some(13));
        assert_eq!(
            rated.min_parental_rating, None,
            "unknown ratings do not filter"
        );
        let paged = request("startIndex=-5&limit=-1").query;
        assert_eq!((paged.start_index, paged.limit), (0, Some(0)));
    }

    #[test]
    fn names_replace_id_lists() {
        let id = "0123456789abcdef0123456789abcdef";
        let both = request(&format!(
            "studios=A|B&studioIds={id}&artists=C&artistIds={id}&albums=D&albumIds={id}"
        ))
        .query
        .values;
        assert_eq!(both.studios, ["A", "B"]);
        assert_eq!((both.artists.len(), both.albums.len()), (1, 1));
        assert!(
            both.studio_ids.is_empty() && both.artist_ids.is_empty() && both.album_ids.is_empty(),
            "the names replace the ids: {both:?}"
        );
        let ids = request(&format!("studioIds={id}&artistIds={id}&albumIds={id}"))
            .query
            .values;
        assert_eq!(
            (
                ids.studio_ids.len(),
                ids.artist_ids.len(),
                ids.album_ids.len()
            ),
            (1, 1, 1),
            "without names the ids filter: {ids:?}"
        );
    }
}
