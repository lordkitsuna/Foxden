//! `LibraryController`'s theme media: an item's theme songs and theme
//! videos (its extras of those types), optionally inherited from the
//! nearest parent that has some.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::AllThemeMediaResult;
use foxden_model::generated::objects::ThemeMediaResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The theme media routes.
pub const THEME_MEDIA_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::GET, "/Items/{itemId}/ThemeSongs", |filter| {
        routing::on(filter, get_theme_songs)
    }),
    ApiRoute::new(Method::GET, "/Items/{itemId}/ThemeVideos", |filter| {
        routing::on(filter, get_theme_videos)
    }),
    ApiRoute::new(Method::GET, "/Items/{itemId}/ThemeMedia", |filter| {
        routing::on(filter, get_theme_media)
    }),
];

/// `GET /Items/{itemId}/ThemeSongs` (`GetThemeSongs`); 404 for an item
/// the user cannot see.
async fn get_theme_songs(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let request = ThemeRequest::read(&state, &authorized, item_id, &params).await?;
    let result = request.result(&state, ExtraType::ThemeSong).await?;
    negotiation.json(&result)
}

/// `GET /Items/{itemId}/ThemeVideos` (`GetThemeVideos`).
async fn get_theme_videos(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let request = ThemeRequest::read(&state, &authorized, item_id, &params).await?;
    let result = request.result(&state, ExtraType::ThemeVideo).await?;
    negotiation.json(&result)
}

/// `GET /Items/{itemId}/ThemeMedia` (`GetThemeMedia`): both, and an
/// empty soundtrack result.
async fn get_theme_media(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let request = ThemeRequest::read(&state, &authorized, item_id, &params).await?;
    let songs = request.result(&state, ExtraType::ThemeSong).await?;
    let videos = request.result(&state, ExtraType::ThemeVideo).await?;
    negotiation.json(&AllThemeMediaResult {
        theme_songs_result: Some(songs),
        theme_videos_result: Some(videos),
        soundtrack_songs_result: Some(ThemeMediaResult {
            items: Vec::new(),
            owner_id: JfGuid::NIL,
            start_index: 0,
            total_record_count: 0,
        }),
    })
}

/// A theme media request: the item, the user and how to list.
struct ThemeRequest {
    user: Option<UserDetails>,
    item: Item,
    inherit_from_parent: bool,
    sort: Vec<SortSpec>,
    options: DtoOptions,
}

impl ThemeRequest {
    /// Reads the request; 404 for an item the user cannot see.
    async fn read(
        state: &AppState,
        authorized: &Authorized<DefaultPolicy>,
        item_id: Uuid,
        params: &QueryParams,
    ) -> Result<Self, ApiError> {
        let user = user_checks::query_user(state, &authorized.auth.info, params).await?;
        let item = item_list::item_or_root(state, user.as_ref(), item_id)
            .await?
            .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
        // `LibraryManager.Sort`: the extras come by sort name, then in the
        // order asked for.
        let mut sort = items_request::sort_specs(params);
        sort.push(SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        });
        Ok(Self {
            user,
            item,
            inherit_from_parent: params
                .optional::<bool>("inheritFromParent")?
                .unwrap_or(false),
            sort,
            options: DtoOptions::all_fields(authorized.auth.info.client.as_deref()),
        })
    }

    /// The item's extras of `extra_type`, or (inheriting) those of its
    /// nearest parent with some.
    async fn result(
        &self,
        state: &AppState,
        extra_type: ExtraType,
    ) -> Result<ThemeMediaResult, ApiError> {
        let mut owner = self.item.clone();
        let themes = loop {
            let themes = self.themes(state, owner.id, extra_type).await?;
            if !themes.is_empty() || !self.inherit_from_parent {
                break themes;
            }
            let parent = match owner.links.parent_id {
                Some(parent_id) => item_list::item(state, parent_id).await?,
                None => None,
            };
            let Some(parent) = parent else {
                break themes;
            };
            owner = parent;
        };
        let items = item_list::item_dtos(state, &themes, &self.options, self.user.as_ref()).await?;
        Ok(ThemeMediaResult {
            total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
            items,
            owner_id: JfGuid::from(owner.id.as_uuid()),
            start_index: 0,
        })
    }

    /// `owner`'s extras of `extra_type`, sorted.
    async fn themes(
        &self,
        state: &AppState,
        owner: ItemId,
        extra_type: ExtraType,
    ) -> Result<Vec<Item>, ApiError> {
        let mut ids = Vec::new();
        for extra in state.database.items().extras(owner).await? {
            if extra.extra_type == Some(extra_type) {
                ids.push(extra.id);
            }
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // Jellyfin's `GetThemeSongs` filters nothing; ours keeps the
        // caller's restrictions, as every other list does.
        let query = ItemQuery {
            ids,
            restrictions: Some(ContentRestrictions::for_viewer(self.user.as_ref())),
            sort: self.sort.clone(),
            total_count: TotalCount::Skip,
            ..ItemQuery::default()
        };
        Ok(state.database.items().query(&query).await?.items)
    }
}
