//! `MoviesController.GetMovieRecommendations`: rows of movies "because
//! you watched", "because you liked", "directed by" and "starring".

use std::collections::HashSet;

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PersonKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_db::ValueFilters;
use foxden_model::JfGuid;
use foxden_model::generated::enums::RecommendationType;
use foxden_model::generated::objects::RecommendationDto;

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

/// The recommendations route.
pub const MOVIES_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/Movies/Recommendations",
    endpoint: |filter| routing::on(filter, get_movie_recommendations),
}];

/// What one row is about.
#[derive(Debug, Clone)]
enum Baseline {
    /// A movie, by id and name.
    Item {
        id: ItemId,
        name: String,
    },
    Person(String),
}

/// A lazily read source of rows of one kind (`IEnumerator`).
struct RowSource {
    kind: RecommendationType,
    baselines: Vec<Baseline>,
    position: usize,
}

/// What every row query shares.
struct RowContext<'a> {
    state: &'a AppState,
    user: Option<&'a UserDetails>,
    options: &'a DtoOptions,
    item_limit: u32,
    kinds: Vec<ItemKind>,
}

/// `GET /Movies/Recommendations`: up to `categoryLimit` rows of up to
/// `itemLimit` movies, taken in turn from the sources (similar to recently
/// played twice, similar to liked twice, directors, actors), ordered by
/// row kind.
async fn get_movie_recommendations(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = request_user(&state, &authorized, &params).await?;
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let parent = items_request::optional_guid(&params, "parentId")?
        .filter(|id| !id.is_nil())
        .map(ItemId::from_uuid);
    let parent = item_list::ancestor_id(&state, user.as_ref(), parent)
        .await?
        .map(ParentFilter::Descendants);
    let category_limit =
        usize::try_from(params.optional::<i32>("categoryLimit")?.unwrap_or(5)).unwrap_or(0);
    let item_limit = u32::try_from(params.optional::<i32>("itemLimit")?.unwrap_or(8)).unwrap_or(0);
    let mut kinds = vec![ItemKind::Movie];
    if state.config.server().enable_external_content_in_suggestions {
        kinds.push(ItemKind::Trailer);
    }
    let context = RowContext {
        state: &state,
        user: user.as_ref(),
        options: &options,
        item_limit,
        kinds,
    };
    let mut sources = baseline_sources(&context, parent).await?;
    let mut rows: Vec<RecommendationDto> = Vec::new();
    // The similar sources come twice: they get extra turns.
    let turns = [0, 0, 1, 1, 2, 3];
    while rows.len() < category_limit {
        let mut any = false;
        for index in turns {
            if let Some(row) = next_row(&context, &mut sources[index]).await? {
                rows.push(row);
                any = true;
                if rows.len() >= category_limit {
                    break;
                }
            }
        }
        if !any {
            break;
        }
    }
    rows.sort_by_key(|row| kind_rank(row.recommendation_type));
    negotiation.json(&rows)
}

/// The four sources: movies the user played recently (most recent first,
/// 7) and liked or made favourite (random, 10, not those), and the
/// directors and the other people of the six most recent.
async fn baseline_sources(
    context: &RowContext<'_>,
    parent: Option<ParentFilter>,
) -> Result<Vec<RowSource>, ApiError> {
    let repository = context.state.database.items();
    let recent_query = ItemQuery {
        parent,
        is_played: Some(true),
        sort: vec![sort(ItemSortField::DatePlayed), sort(ItemSortField::Random)],
        limit: Some(7),
        ..user_query(context.user, vec![ItemKind::Movie])
    };
    let recent = repository.query(&recent_query).await?.items;
    let liked_query = ItemQuery {
        parent,
        is_favorite_or_liked: Some(true),
        exclude_ids: recent.iter().map(|movie| movie.id).collect(),
        sort: vec![sort(ItemSortField::Random)],
        limit: Some(10),
        ..user_query(context.user, context.kinds.clone())
    };
    let liked = repository.query(&liked_query).await?.items;
    let latest = &recent[..recent.len().min(6)];
    let directors = people_of(latest, |kind| kind == PersonKind::Director);
    // Jellyfin's "actors" query leaves no one out (its exclusion of
    // directors never applies).
    let actors = people_of(latest, |_| true);
    let items = |movies: Vec<Item>| {
        movies
            .into_iter()
            .map(|movie| Baseline::Item {
                id: movie.id,
                name: movie.names.name,
            })
            .collect()
    };
    let names = |names: Vec<String>| names.into_iter().map(Baseline::Person).collect();
    Ok(vec![
        source(RecommendationType::SimilarToRecentlyPlayed, items(recent)),
        source(RecommendationType::SimilarToLikedItem, items(liked)),
        source(
            RecommendationType::HasDirectorFromRecentlyPlayed,
            names(directors),
        ),
        source(
            RecommendationType::HasActorFromRecentlyPlayed,
            names(actors),
        ),
    ])
}

/// The next row of `source` that has movies, if any.
async fn next_row(
    context: &RowContext<'_>,
    source: &mut RowSource,
) -> Result<Option<RecommendationDto>, ApiError> {
    while let Some(baseline) = source.baselines.get(source.position).cloned() {
        source.position += 1;
        let movies = row_movies(context, source.kind, &baseline).await?;
        if movies.is_empty() {
            continue;
        }
        let items =
            item_list::item_dtos(context.state, &movies, context.options, context.user).await?;
        let (name, category) = match &baseline {
            Baseline::Item { id, name } => (name.clone(), id.as_uuid()),
            Baseline::Person(name) => (name.clone(), foxden_core::md5_guid(name)),
        };
        return Ok(Some(RecommendationDto {
            baseline_item_name: Some(name),
            category_id: JfGuid::from(category),
            items: Some(items),
            recommendation_type: source.kind,
        }));
    }
    Ok(None)
}

/// A row's movies. Jellyfin's "similar" rows do not look at the baseline
/// (the same first movies for every one); ours take the first by sort
/// name. Person rows: the person's movies (directed, for directors),
/// once per IMDb id.
async fn row_movies(
    context: &RowContext<'_>,
    kind: RecommendationType,
    baseline: &Baseline,
) -> Result<Vec<Item>, ApiError> {
    let repository = context.state.database.items();
    let mut query = ItemQuery {
        limit: Some(context.item_limit),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        ..user_query(context.user, context.kinds.clone())
    };
    let Baseline::Person(name) = baseline else {
        return Ok(repository.query(&query).await?.items);
    };
    query.limit = Some(context.item_limit.saturating_add(2));
    query.values = ValueFilters {
        person: Some(name.clone()),
        person_kinds: if kind == RecommendationType::HasDirectorFromRecentlyPlayed {
            vec![PersonKind::Director]
        } else {
            Vec::new()
        },
        ..ValueFilters::default()
    };
    let mut seen = HashSet::new();
    let mut movies = Vec::new();
    for movie in repository.query(&query).await?.items {
        let imdb = movie.provider_ids.get("Imdb").map(str::to_owned);
        if imdb.is_none_or(|imdb| seen.insert(imdb)) {
            movies.push(movie);
        }
    }
    movies.truncate(usize::try_from(context.item_limit).unwrap_or(usize::MAX));
    Ok(movies)
}

/// The distinct names (ignoring case and diacritics) of the people of
/// `movies` matching `wanted`, in credit order.
fn people_of(movies: &[Item], wanted: impl Fn(PersonKind) -> bool) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for movie in movies {
        for person in movie.people.iter().filter(|person| wanted(person.kind)) {
            let key = foxden_core::ordinal_ignore_case::fold(&foxden_core::remove_diacritics(
                &person.name,
            ));
            if seen.insert(key) {
                names.push(person.name.clone());
            }
        }
    }
    names
}

fn user_query(user: Option<&UserDetails>, kinds: Vec<ItemKind>) -> ItemQuery {
    ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        include_kinds: kinds,
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

const fn sort(field: ItemSortField) -> SortSpec {
    SortSpec {
        field,
        direction: SortDirection::Descending,
    }
}

const fn source(kind: RecommendationType, baselines: Vec<Baseline>) -> RowSource {
    RowSource {
        kind,
        baselines,
        position: 0,
    }
}

/// `RecommendationType`'s declaration order.
fn kind_rank(kind: RecommendationType) -> usize {
    RecommendationType::ALL
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(usize::MAX)
}

/// The requested user (or the caller); none for an API key or an
/// unknown user.
async fn request_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
) -> Result<Option<UserDetails>, ApiError> {
    let requested = items_request::optional_guid(params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}
