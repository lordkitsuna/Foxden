//! `/foxden/Denkeeper/Search` and `/foxden/Denkeeper/Commands/{commandId}`
//! (ADR 0081, our extension): an administrator asks Denkeeper to search
//! for missing episodes, from the player's "Up next" card, and follows
//! the search.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_providers::DenkeeperClient;
use foxden_providers::DenkeeperError;
use foxden_providers::SearchProgress;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::denkeeper::denkeeper_routes;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;

/// The most episodes one search asks for.
const MAX_EPISODES: usize = 100;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const DENKEEPER_SEARCH_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Denkeeper/Search",
        summary: "Asks Denkeeper to search for episodes (its EpisodeSearch).",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<SearchBody>)),
        answers: &[
            AnswerDoc::json(200, "The search.", foxden_openapi::schema::<SearchDto>),
            AnswerDoc::status(400, "No episodes, or more than 100."),
            AnswerDoc::status(404, "No Denkeeper connection."),
            AnswerDoc::status(502, "Denkeeper refused or cannot be reached."),
        ],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Denkeeper/Commands/{commandId}",
        summary: "How far a search Denkeeper runs got.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The search.", foxden_openapi::schema::<SearchDto>),
            AnswerDoc::status(404, "No Denkeeper connection, or no such command."),
            AnswerDoc::status(502, "Denkeeper refused or cannot be reached."),
        ],
    },
];

/// The routes.
pub const DENKEEPER_SEARCH_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Denkeeper/Search",
        endpoint: |filter| routing::on(filter, search),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Denkeeper/Commands/{commandId}",
        endpoint: |filter| routing::on(filter, command),
    },
];

/// The episodes to search for.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct SearchBody {
    /// Denkeeper's episode ids (`/foxden/Denkeeper/Episodes`).
    #[serde(default)]
    episode_ids: Vec<i64>,
}

/// A search on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct SearchDto {
    command_id: i64,
    progress: ProgressDto,
}

/// `SearchProgress` on the wire.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
enum ProgressDto {
    /// Queued or running.
    Searching,
    /// It grabbed something; Denkeeper downloads it.
    Found,
    /// It ended without grabbing anything.
    NothingFound,
    /// It ended without saying what it grabbed.
    Finished,
    /// It failed or was stopped.
    Failed,
}

impl From<SearchProgress> for ProgressDto {
    fn from(progress: SearchProgress) -> Self {
        match progress {
            SearchProgress::Searching => Self::Searching,
            SearchProgress::Found => Self::Found,
            SearchProgress::NothingFound => Self::NothingFound,
            SearchProgress::Finished => Self::Finished,
            SearchProgress::Failed => Self::Failed,
        }
    }
}

/// The configured client, or 404.
fn client(state: &AppState) -> Result<DenkeeperClient, ApiError> {
    let settings = denkeeper_routes::load_settings(state)
        .map_err(|error| ApiError::Internal(format!("reading denkeeper.toml: {error}")))?;
    match settings.client(&state.denkeeper.http) {
        Ok(Some(client)) => Ok(client),
        Ok(None) | Err(_) => Err(ApiError::Status(StatusCode::NOT_FOUND)),
    }
}

/// Denkeeper's failure as an answer: 404 for an unknown command, else 502.
fn failed(error: &DenkeeperError) -> ApiError {
    if *error == DenkeeperError::NotFound {
        return ApiError::Status(StatusCode::NOT_FOUND);
    }
    tracing::warn!(%error, "a Denkeeper search");
    ApiError::Status(StatusCode::BAD_GATEWAY)
}

/// `POST /foxden/Denkeeper/Search`, body `{EpisodeIds}`.
async fn search(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<SearchBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("search"))?;
    if body.episode_ids.is_empty() || body.episode_ids.len() > MAX_EPISODES {
        return Err(ApiError::Validation(vec![(
            "EpisodeIds".to_owned(),
            vec![format!("Between 1 and {MAX_EPISODES} episodes.")],
        )]));
    }
    let client = client(&state)?;
    let started = client
        .search_episodes(&body.episode_ids)
        .await
        .map_err(|error| failed(&error))?;
    let dto = SearchDto {
        command_id: started.id,
        progress: started.progress().into(),
    };
    Ok(Json(dto).into_response())
}

/// `GET /foxden/Denkeeper/Commands/{commandId}`.
async fn command(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(command_id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(command_id) = command_id.parse::<i64>() else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let client = client(&state)?;
    let found = client
        .command(command_id)
        .await
        .map_err(|error| failed(&error))?;
    if found.progress() != SearchProgress::Searching {
        // Its episodes may have changed: ask again next time.
        state.denkeeper.episodes.forget();
    }
    let dto = SearchDto {
        command_id: found.id,
        progress: found.progress().into(),
    };
    Ok(Json(dto).into_response())
}
