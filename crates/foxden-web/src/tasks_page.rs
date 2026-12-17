//! The dashboard's scheduled tasks, as jellyfin-web's: every visible task
//! by category with its last run (when, how long, how it ended) or its
//! progress, and Start or Stop (`/web/dashboard/tasks`); one task's page
//! with its triggers, each removable, and a form adding one
//! (`/web/dashboard/tasks/{id}`). Plain forms; the trigger form shows
//! every field and the server keeps those its type uses.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::DayOfWeek;
use foxden_model::generated::enums::TaskCompletionStatus;
use foxden_model::generated::enums::TaskState;
use foxden_model::generated::enums::TaskTriggerInfoType;
use foxden_model::generated::objects::TaskInfo;
use foxden_model::generated::objects::TaskTriggerInfo;
use leptos::prelude::*;
use serde::Deserialize;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// Ticks in a minute and in an hour.
const TICKS_PER_MINUTE: i64 = 600_000_000;
const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;
/// jellyfin-web's interval choices, in minutes.
const INTERVAL_MINUTES: [i64; 11] = [15, 30, 45, 60, 120, 180, 240, 360, 480, 720, 1440];
/// The days, Sunday first, as jellyfin-web lists them.
const DAYS: [DayOfWeek; 7] = [
    DayOfWeek::Sunday,
    DayOfWeek::Monday,
    DayOfWeek::Tuesday,
    DayOfWeek::Wednesday,
    DayOfWeek::Thursday,
    DayOfWeek::Friday,
    DayOfWeek::Saturday,
];

/// `GET /web/dashboard/tasks`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let mut tasks: Vec<TaskInfo> = state
        .api
        .get(&caller, "/ScheduledTasks?isHidden=false")
        .await?;
    tasks.sort_by(|left, right| (&left.category, &left.name).cmp(&(&right.category, &right.name)));
    let text = caller.translations();
    let title = text.get("TabScheduledTasks");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let mut groups: Vec<(String, Vec<TaskInfo>)> = Vec::new();
        for task in tasks {
            let category = task.category.clone().unwrap_or_default();
            match groups.last_mut() {
                Some((last, members)) if *last == category => members.push(task),
                _ => groups.push((category, vec![task])),
            }
        }
        let groups = groups
            .into_iter()
            .map(|(category, members)| {
                view! {
                    <h2>{category}</h2>
                    <ul class="user-list">{members.into_iter().map(|task| task_row(task, text)).collect_view()}</ul>
                }
            })
            .collect_view();
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Tasks>{groups}</DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// One task: its name, its last run or progress, Start or Stop.
fn task_row(task: TaskInfo, text: Translations) -> impl IntoView + use<> {
    let id = task.id.clone().unwrap_or_default();
    let status = task_status(&task, text);
    let running = task.state != TaskState::Idle;
    let (action, label) = if running {
        (format!("web/dashboard/tasks/{id}/stop"), "ButtonStop")
    } else {
        (format!("web/dashboard/tasks/{id}/start"), "ButtonStart")
    };
    view! {
        <li class="user-row">
            <span class="user-text">
                <a href=format!("web/dashboard/tasks/{id}")><strong>{task.name.unwrap_or_default()}</strong></a>
                <span class="muted">{status}</span>
            </span>
            <form method="post" action=action data-in-place="">
                <button class="button secondary" type="submit">{text.get(label)}</button>
            </form>
        </li>
    }
}

/// What a task is doing, or how it last ran (jellyfin-web's
/// `TaskLastRan` and `TaskProgress`).
fn task_status(task: &TaskInfo, text: Translations) -> String {
    match task.state {
        TaskState::Running => {
            let percent = task.current_progress_percentage.unwrap_or(0.0);
            format!("{percent:.0}%")
        }
        TaskState::Cancelling => text.get("LabelStopping").to_owned(),
        TaskState::Idle => {
            let Some(result) = &task.last_execution_result else {
                return String::new();
            };
            let start = result.start_time_utc.into_datetime();
            let end = result.end_time_utc.into_datetime();
            let ended = end.format("%Y-%m-%d %H:%M").to_string();
            let line = text
                .get("LabelScheduledTaskLastRan")
                .replace("{0}", &ended)
                .replace("{1}", &duration_text((end - start).num_seconds()));
            let outcome = match result.status {
                TaskCompletionStatus::Failed => Some("LabelFailed"),
                TaskCompletionStatus::Cancelled => Some("LabelCancelled"),
                TaskCompletionStatus::Aborted => Some("LabelAbortedByServerShutdown"),
                TaskCompletionStatus::Completed => None,
            };
            match outcome {
                Some(key) => format!("{line} ({})", text.get(key)),
                None => line,
            }
        }
    }
}

/// A duration as "1h 2m", "3m 4s" or "5s".
fn duration_text(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
}

/// `GET /web/dashboard/tasks/{id}`.
pub async fn show_task(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !is_task_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let task: TaskInfo = state
        .api
        .get(&caller, &format!("/ScheduledTasks/{id}"))
        .await?;
    let text = caller.translations();
    let title = task.name.clone().unwrap_or_default();
    let heading = title.clone();
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let triggers = task
            .triggers
            .clone()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(index, trigger)| {
                let action = format!("web/dashboard/tasks/{id}/triggers?remove={index}");
                view! {
                    <li>
                        <span>{trigger_name(trigger, text)}</span>
                        <form method="post" action=action data-in-place="">
                            <button class="button secondary" type="submit">{text.get("ButtonRemove")}</button>
                        </form>
                    </li>
                }
            })
            .collect_view();
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{heading}</h1>
                <DashboardFrame current=DashboardPage::Tasks>
                    <p>{task.description.clone().unwrap_or_default()}</p>
                    <h2>{text.get("HeaderTaskTriggers")}</h2>
                    <ul class="folder-list">{triggers}</ul>
                    {trigger_form(&id, text)}
                </DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// A trigger in words (jellyfin-web's `getTriggerFriendlyName`).
fn trigger_name(trigger: &TaskTriggerInfo, text: Translations) -> String {
    let time = clock(trigger.time_of_day_ticks.unwrap_or(0));
    match trigger.r#type {
        TaskTriggerInfoType::DailyTrigger => text.format("DailyAt", &time),
        TaskTriggerInfoType::WeeklyTrigger => {
            let day = trigger
                .day_of_week
                .map(|day| text.get(day.as_str()))
                .unwrap_or_default();
            text.get("WeeklyAt")
                .replace("{0}", day)
                .replace("{1}", &time)
        }
        TaskTriggerInfoType::IntervalTrigger => {
            let minutes = trigger.interval_ticks.unwrap_or(0) / TICKS_PER_MINUTE;
            match minutes {
                60 => text.get("EveryHour").to_owned(),
                minutes if minutes < 60 => text.format("EveryXMinutes", &minutes.to_string()),
                minutes => text.format("EveryXHours", &(minutes / 60).to_string()),
            }
        }
        TaskTriggerInfoType::StartupTrigger => text.get("OnApplicationStartup").to_owned(),
    }
}

/// A time of day from ticks after midnight, "03:30".
fn clock(ticks: i64) -> String {
    let minutes = ticks / TICKS_PER_MINUTE;
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

/// The form adding a trigger: every field, the server keeps those the
/// chosen type uses.
fn trigger_form(id: &str, text: Translations) -> impl IntoView + use<> {
    let types = [
        ("DailyTrigger", "OptionDaily"),
        ("WeeklyTrigger", "OptionWeekly"),
        ("IntervalTrigger", "OptionOnInterval"),
        ("StartupTrigger", "OnApplicationStartup"),
    ]
    .into_iter()
    .map(|(value, label)| view! { <option value=value>{text.get(label)}</option> })
    .collect_view();
    let days = DAYS
        .into_iter()
        .map(|day| view! { <option value=day.as_str()>{text.get(day.as_str())}</option> })
        .collect_view();
    let times = (0..96)
        .map(|quarter| {
            let ticks = i64::from(quarter) * 15 * TICKS_PER_MINUTE;
            view! { <option value=ticks.to_string()>{clock(ticks)}</option> }
        })
        .collect_view();
    let intervals = INTERVAL_MINUTES
        .into_iter()
        .map(|minutes| {
            let ticks = minutes * TICKS_PER_MINUTE;
            let trigger = TaskTriggerInfo {
                r#type: TaskTriggerInfoType::IntervalTrigger,
                interval_ticks: Some(ticks),
                ..TaskTriggerInfo::default()
            };
            view! { <option value=ticks.to_string()>{trigger_name(&trigger, text)}</option> }
        })
        .collect_view();
    view! {
        <form class="settings-form config-form" method="post" action=format!("web/dashboard/tasks/{id}/triggers") data-in-place="">
            <h2>{text.get("ButtonAddScheduledTaskTrigger")}</h2>
            <label class="settings-field">{text.get("LabelTriggerType")}<select name="type">{types}</select></label>
            <label class="settings-field">{text.get("LabelDay")}<select name="day">{days}</select></label>
            <label class="settings-field">{text.get("LabelTime")}<select name="time">{times}</select></label>
            <label class="settings-field">{text.get("LabelEveryXMinutes")}<select name="interval">{intervals}</select></label>
            <label class="settings-field">
                {text.get("LabelTimeLimitHours")}
                <input class="text-field" type="number" name="limit" min="0" step="0.5"/>
            </label>
            <button class="button" type="submit">{text.get("Add")}</button>
        </form>
    }
}

/// The trigger the form posted.
fn posted_trigger(form: &PostedForm) -> Option<TaskTriggerInfo> {
    let kind = match form.value("type")? {
        "DailyTrigger" => TaskTriggerInfoType::DailyTrigger,
        "WeeklyTrigger" => TaskTriggerInfoType::WeeklyTrigger,
        "IntervalTrigger" => TaskTriggerInfoType::IntervalTrigger,
        "StartupTrigger" => TaskTriggerInfoType::StartupTrigger,
        _ => return None,
    };
    let number = |name: &str| form.value(name).and_then(|value| value.parse::<i64>().ok());
    let mut trigger = TaskTriggerInfo {
        r#type: kind,
        ..TaskTriggerInfo::default()
    };
    match kind {
        TaskTriggerInfoType::DailyTrigger => trigger.time_of_day_ticks = number("time"),
        TaskTriggerInfoType::WeeklyTrigger => {
            trigger.time_of_day_ticks = number("time");
            trigger.day_of_week = DAYS
                .into_iter()
                .find(|day| Some(day.as_str()) == form.value("day"));
        }
        TaskTriggerInfoType::IntervalTrigger => {
            trigger.interval_ticks = number("interval").filter(|ticks| *ticks > 0);
        }
        TaskTriggerInfoType::StartupTrigger => {}
    }
    let hours = form
        .value("limit")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|hours| hours.is_finite() && *hours > 0.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "hours far below 2^63 ticks"
    )]
    let limit = hours.map(|hours| (hours * TICKS_PER_HOUR as f64) as i64);
    trigger.max_runtime_ticks = limit;
    Some(trigger)
}

/// `POST /web/dashboard/tasks/{id}/triggers[?remove=n]`: adds the posted
/// trigger, or removes trigger n.
pub async fn update_triggers(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(query): Query<RemoveQuery>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !is_task_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let task: TaskInfo = state
        .api
        .get(&caller, &format!("/ScheduledTasks/{id}"))
        .await?;
    let mut triggers = task.triggers.unwrap_or_default();
    match query.remove {
        Some(index) if index < triggers.len() => {
            triggers.remove(index);
        }
        Some(_) => return Ok(StatusCode::BAD_REQUEST.into_response()),
        None => match posted_trigger(&PostedForm::parse(&body)) {
            Some(trigger) => triggers.push(trigger),
            None => return Ok(StatusCode::BAD_REQUEST.into_response()),
        },
    }
    state
        .api
        .post_ignoring_answer(
            &caller,
            &format!("/ScheduledTasks/{id}/Triggers"),
            &triggers,
        )
        .await?;
    Ok(Redirect::to(&caller.base().web(&format!("dashboard/tasks/{id}"))).into_response())
}

/// Which trigger to remove.
#[derive(Debug, Default, Deserialize)]
pub struct RemoveQuery {
    #[serde(default)]
    remove: Option<usize>,
}

/// `POST /web/dashboard/tasks/{id}/start`.
pub async fn start(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    run(&state, &caller, &headers, &id, true).await
}

/// `POST /web/dashboard/tasks/{id}/stop`.
pub async fn stop(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    run(&state, &caller, &headers, &id, false).await
}

async fn run(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    id: &str,
    starting: bool,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !is_task_id(id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    let path = format!("/ScheduledTasks/Running/{id}");
    if starting {
        state.api.post_empty(caller, &path).await?;
    } else {
        state.api.delete(caller, &path).await?;
    }
    Ok(Redirect::to(&caller.base().web("dashboard/tasks")).into_response())
}

/// A task id as the API gives them (hex digits).
fn is_task_id(id: &str) -> bool {
    user_data_change::is_item_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_times_read_simply() {
        assert_eq!(duration_text(3_725), "1h 2m");
        assert_eq!(duration_text(184), "3m 4s");
        assert_eq!(duration_text(5), "5s");
        assert_eq!(clock(3 * TICKS_PER_HOUR + 30 * TICKS_PER_MINUTE), "03:30");
    }

    #[test]
    fn posted_triggers_keep_their_types_fields() {
        let weekly = posted_trigger(&PostedForm::parse(
            "type=WeeklyTrigger&day=Friday&time=12600000000&interval=9000000000&limit=1.5",
        ))
        .expect("a trigger");
        assert_eq!(weekly.day_of_week, Some(DayOfWeek::Friday));
        assert_eq!(weekly.time_of_day_ticks, Some(12_600_000_000));
        assert_eq!(weekly.interval_ticks, None, "not a weekly field");
        assert_eq!(weekly.max_runtime_ticks, Some(54_000_000_000));
        let interval = posted_trigger(&PostedForm::parse(
            "type=IntervalTrigger&interval=36000000000",
        ))
        .expect("a trigger");
        assert_eq!(interval.interval_ticks, Some(36_000_000_000));
        assert!(posted_trigger(&PostedForm::parse("type=Never")).is_none());
    }
}
