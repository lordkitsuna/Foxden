//! `/foxden/Denkeeper/Episodes` (ADR 0081, our extension): what
//! Denkeeper says of the episodes of a season the library lacks, for
//! the player's "Up next" card.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ProviderIds;
use foxden_providers::EpisodeStatus;
use foxden_providers::SeriesLookup;
use schemars::JsonSchema;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::denkeeper::denkeeper_routes;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::http::foxden_openapi::QueryDoc;
use crate::http::foxden_openapi::QueryKind;
use crate::items::item_list;
use crate::users::user_checks;

/// How long a request waits for Denkeeper, its series found or not: the
/// player waits for the answer before it plays on by itself. A longer
/// lookup goes on in the background and is kept.
const LOOKUP_TIME: Duration = Duration::from_secs(3);

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const DENKEEPER_EPISODE_DOCS: &[FoxdenDoc] = &[FoxdenDoc {
    method: Method::GET,
    path: "/foxden/Denkeeper/Episodes",
    summary: "What Denkeeper says of the episodes of a season the library lacks, in the series of an episode the caller may see.",
    access: Access::User,
    query: &[
        QueryDoc::required("episodeId", QueryKind::Guid, "An episode of the series."),
        QueryDoc::required(
            "season",
            QueryKind::Integer,
            "The season number: the episode's own, or the next.",
        ),
        QueryDoc::optional(
            "first",
            QueryKind::Integer,
            "The first episode number asked about; from the season's first when absent.",
        ),
        QueryDoc::optional(
            "last",
            QueryKind::Integer,
            "The last episode number asked about; to the season's last when absent.",
        ),
    ],
    body: None,
    answers: &[
        AnswerDoc::json(
            200,
            "The episodes Denkeeper lists in the range, and whether the caller may ask it to search.",
            foxden_openapi::schema::<GapDto>,
        ),
        AnswerDoc::status(400, "A season other than the episode's own or the next."),
        AnswerDoc::status(
            404,
            "No such episode, no Denkeeper connection, or Denkeeper does not have the series.",
        ),
        AnswerDoc::status(
            502,
            "Denkeeper failed lately, cannot be reached or took over 3 s (a slow answer is kept for the next request).",
        ),
    ],
}];

/// The routes.
pub const DENKEEPER_EPISODE_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/foxden/Denkeeper/Episodes",
    endpoint: |filter| routing::on(filter, episodes),
}];

/// What Denkeeper lists in a gap.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct GapDto {
    episodes: Vec<GapEpisodeDto>,
    /// Whether the caller may ask Denkeeper to search
    /// (`/foxden/Denkeeper/Search`, administrators).
    can_search: bool,
}

/// An episode Denkeeper lists.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct GapEpisodeDto {
    season_number: i32,
    episode_number: i32,
    status: GapStatus,
    /// Denkeeper's id for it, to ask for a search.
    denkeeper_id: i64,
}

/// `EpisodeStatus` on the wire.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
enum GapStatus {
    /// Aired and wanted, without a file.
    Missing,
    /// Aired; the user chose not to get it.
    NotWanted,
    /// Denkeeper has its file; the library has not scanned it yet.
    NotScanned,
    /// Not aired yet, or its air date is unknown.
    NotAired,
}

impl From<EpisodeStatus> for GapStatus {
    fn from(status: EpisodeStatus) -> Self {
        match status {
            EpisodeStatus::Missing => Self::Missing,
            EpisodeStatus::NotWanted => Self::NotWanted,
            EpisodeStatus::NotScanned => Self::NotScanned,
            EpisodeStatus::NotAired => Self::NotAired,
        }
    }
}

/// `GET /foxden/Denkeeper/Episodes?episodeId=&season=&first=&last=`.
async fn episodes(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid(
        "episodeId",
        query.required("episodeId")?,
    )?);
    query.required("season")?;
    let Some(season) = query.optional::<i32>("season")? else {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    };
    let first: Option<i32> = query.optional("first")?;
    let last: Option<i32> = query.optional("last")?;
    let not_found = || ApiError::Status(StatusCode::NOT_FOUND);
    let episode = item_list::visible_to_request(&state, &authorized.auth, id)
        .await?
        .filter(|item| item.kind == ItemKind::Episode)
        .ok_or_else(not_found)?;
    // Only the gaps the player asks about: in the episode's season, or
    // before the next season's first episodes.
    let own_season = episode.parent_index_number.filter(|own| *own > 0);
    if !own_season.is_some_and(|own| season == own || Some(season) == own.checked_add(1)) {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    }
    let series_id = episode.links.series_id.ok_or_else(not_found)?;
    let settings = denkeeper_routes::read_settings(&state).await?;
    let client = match settings.client(&state.denkeeper.http) {
        Ok(Some(client)) => client,
        Ok(None) => return Err(not_found()),
        Err(error) => {
            tracing::warn!(%error, "the Denkeeper connection is unusable");
            return Err(not_found());
        }
    };
    let key = series_id.to_string();
    let episodes = Arc::clone(&state.denkeeper.episodes);
    // The series' own ids are needed only to find it in Denkeeper.
    let series_ids = if episodes.knows_series(&key) {
        ProviderIds::default()
    } else {
        match item_list::item(&state, series_id).await? {
            Some(series) => series.provider_ids,
            None => ProviderIds::default(),
        }
    };
    let episode_ids = episode.provider_ids;
    // In a task of its own: a lookup past `LOOKUP_TIME` goes on and
    // fills the cache for the next request.
    let asked = tokio::spawn(async move {
        let lookup = SeriesLookup {
            key: &key,
            episode: &episode_ids,
            series: &series_ids,
        };
        episodes.season(&client, lookup, season).await
    });
    let listed = match tokio::time::timeout(LOOKUP_TIME, asked).await {
        Ok(Ok(Ok(Some(listed)))) => listed,
        Ok(Ok(Ok(None))) => return Err(not_found()),
        Ok(Ok(Err(error))) => {
            tracing::warn!(%error, "asking Denkeeper about missing episodes");
            return Err(ApiError::Status(StatusCode::BAD_GATEWAY));
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "the Denkeeper lookup failed");
            return Err(ApiError::Status(StatusCode::BAD_GATEWAY));
        }
        Err(_) => {
            tracing::warn!(
                "Denkeeper took too long to say what episodes are missing; the answer is kept for the next request"
            );
            return Err(ApiError::Status(StatusCode::BAD_GATEWAY));
        }
    };
    let now = Utc::now();
    let mut answer = Vec::new();
    for listed in listed.iter() {
        let number = listed.episode_number;
        let in_range =
            first.is_none_or(|first| number >= first) && last.is_none_or(|last| number <= last);
        if listed.season_number == season && in_range {
            answer.push(GapEpisodeDto {
                season_number: listed.season_number,
                episode_number: number,
                status: listed.status(now).into(),
                denkeeper_id: listed.id,
            });
        }
    }
    answer.sort_by_key(|episode| episode.episode_number);
    let gap = GapDto {
        episodes: answer,
        can_search: user_checks::is_admin(&authorized.auth.info),
    };
    Ok(Json(gap).into_response())
}
