//! `ScheduledTasksController` (administrators): the tasks, running and
//! cancelling them, their triggers.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_model::generated::objects::TaskInfo;
use jf_model::generated::objects::TaskTriggerInfo;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::task_manager::RunOptions;
use crate::task_trigger::TaskTrigger;

/// The scheduled task routes.
pub const SCHEDULED_TASKS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/ScheduledTasks",
        endpoint: |filter| routing::on(filter, get_tasks),
    },
    ApiRoute {
        method: Method::GET,
        path: "/ScheduledTasks/{taskId}",
        endpoint: |filter| routing::on(filter, get_task),
    },
    ApiRoute {
        method: Method::POST,
        path: "/ScheduledTasks/Running/{taskId}",
        endpoint: |filter| routing::on(filter, start_task),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/ScheduledTasks/Running/{taskId}",
        endpoint: |filter| routing::on(filter, stop_task),
    },
    ApiRoute {
        method: Method::POST,
        path: "/ScheduledTasks/{taskId}/Triggers",
        endpoint: |filter| routing::on(filter, update_triggers),
    },
];

/// `GET /ScheduledTasks?isHidden=&isEnabled=`: by name.
async fn get_tasks(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let is_hidden = params.optional_bool("isHidden")?;
    let is_enabled = params.optional_bool("isEnabled")?;
    let culture = state.config.server().ui_culture.clone();
    let mut tasks: Vec<TaskInfo> = Vec::new();
    for worker in state.tasks.workers() {
        let task = worker.task();
        if is_hidden.is_some_and(|hidden| hidden != task.is_hidden())
            || is_enabled.is_some_and(|enabled| enabled != task.is_enabled())
        {
            continue;
        }
        tasks.push(worker.info(&culture));
    }
    tasks.sort_by(|left, right| left.name.cmp(&right.name));
    negotiation.json(&tasks)
}

/// `GET /ScheduledTasks/{taskId}` (404 for none).
async fn get_task(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let worker = state
        .tasks
        .find(&task_id)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    negotiation.json(&worker.info(&state.config.server().ui_culture))
}

/// `POST /ScheduledTasks/Running/{taskId}`: runs it now (nothing when it
/// runs already, as Jellyfin's unawaited failure).
async fn start_task(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let worker = state
        .tasks
        .find(&task_id)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    state.tasks.execute(&state, &worker, RunOptions::default());
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /ScheduledTasks/Running/{taskId}`: cancels it; a task that does
/// not run is Jellyfin's `InvalidOperationException` (500).
async fn stop_task(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let worker = state
        .tasks
        .find(&task_id)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if !worker.cancel() {
        return Err(ApiError::Internal(
            "Cannot cancel a Task unless it is in the Running state.".to_owned(),
        ));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /ScheduledTasks/{taskId}/Triggers` (body `TaskTriggerInfo[]`):
/// replaces the triggers. One missing the values its type needs is 400
/// and nothing is saved (Jellyfin saves it first).
async fn update_triggers(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    body: Result<JsonBody<Vec<TaskTriggerInfo>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let worker = state
        .tasks
        .find(&task_id)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let JsonBody(triggers) = body.map_err(|rejection| rejection.for_parameter("triggerInfos"))?;
    for trigger in &triggers {
        TaskTrigger::from_info(trigger)
            .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
    }
    worker
        .set_triggers(triggers)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    state.tasks.start_triggers(&state, &worker, false);
    Ok(StatusCode::NO_CONTENT.into_response())
}
