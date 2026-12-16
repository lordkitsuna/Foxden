//! The dashboard's home (`/web/dashboard`, administrators only), as
//! jellyfin-web's: the server (name and versions, scan all libraries,
//! restart, shut down), running tasks, the devices active in the last 16
//! minutes, the last day's activity, the last week's alerts and the
//! server's folders with their free space; and our About block. The
//! buttons are plain forms; restart and shut down ask first in a popover.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::TaskState;
use foxden_model::generated::objects::ActivityLogEntry;
use foxden_model::generated::objects::ActivityLogEntryQueryResult;
use foxden_model::generated::objects::FolderStorageDto;
use foxden_model::generated::objects::SessionInfoDto;
use foxden_model::generated::objects::SystemInfo;
use foxden_model::generated::objects::SystemStorageDto;
use foxden_model::generated::objects::TaskInfo;
use leptos::prelude::*;

use crate::about_page::AboutBlock;
use crate::about_page::AboutFacts;
use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// jellyfin-web's limits: devices active within 16 minutes, 7 activity
/// entries of the last day, 4 alerts of the last week.
const ACTIVE_WITHIN_SECONDS: u32 = 960;
const ACTIVITY_LIMIT: u32 = 7;
const ALERT_LIMIT: u32 = 4;
/// The task "Scan All Libraries" starts (Jellyfin's key).
const SCAN_TASK_KEY: &str = "RefreshLibrary";

/// What the home shows.
struct Overview {
    info: SystemInfo,
    tasks: Vec<TaskInfo>,
    sessions: Vec<SessionInfoDto>,
    activity: Vec<ActivityLogEntry>,
    alerts: Vec<ActivityLogEntry>,
    storage: SystemStorageDto,
    about: AboutFacts,
}

impl Overview {
    async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        let now = chrono::Utc::now();
        let since = |days: i64| (now - chrono::TimeDelta::days(days)).format("%Y-%m-%dT%H:%M:%SZ");
        let activity_path = format!(
            "/System/ActivityLog/Entries?startIndex=0&limit={ACTIVITY_LIMIT}&minDate={}&hasUserId=true",
            since(1)
        );
        let alerts_path = format!(
            "/System/ActivityLog/Entries?startIndex=0&limit={ALERT_LIMIT}&minDate={}&hasUserId=false",
            since(7)
        );
        let sessions_path = format!("/Sessions?activeWithinSeconds={ACTIVE_WITHIN_SECONDS}");
        let (info, tasks, sessions, activity, alerts, storage, about) = futures_util::join!(
            api.get::<SystemInfo>(caller, "/System/Info"),
            api.get::<Vec<TaskInfo>>(caller, "/ScheduledTasks?isHidden=false"),
            api.get::<Vec<SessionInfoDto>>(caller, &sessions_path),
            api.get::<ActivityLogEntryQueryResult>(caller, &activity_path),
            api.get::<ActivityLogEntryQueryResult>(caller, &alerts_path),
            api.get::<SystemStorageDto>(caller, "/System/Info/Storage"),
            AboutFacts::load(api, caller),
        );
        Ok(Self {
            info: info?,
            tasks: tasks?,
            sessions: sessions?,
            activity: activity?.items,
            alerts: alerts?.items,
            storage: storage?,
            about: about?,
        })
    }
}

/// The shell for a dashboard page; refused unless the user is an
/// administrator.
pub async fn admin_shell(api: &ApiClient, caller: &Caller) -> Result<ShellData, PageError> {
    let shell = ShellData::load(api, caller).await?;
    if !shell.is_administrator {
        return Err(PageError(ApiFailure::Status(StatusCode::FORBIDDEN)));
    }
    Ok(shell.in_section(Section::Dashboard))
}

/// A dashboard page titled `title`, `current` marked in the section list,
/// with `content` built inside the page (components need its context).
pub fn render_page<V: IntoView + 'static>(
    state: &WebState,
    caller: &Caller,
    shell: ShellData,
    title: &str,
    current: DashboardPage,
    content: impl FnOnce() -> V + 'static,
) -> Response {
    let spoilers = shell.spoilers;
    let heading = title.to_owned();
    let body = move || {
        let inner = content();
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{heading}</h1>
                <DashboardFrame current=current>{inner}</DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
    };
    page_shell::render(page, body)
}

/// `GET /web/dashboard`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = admin_shell(&state.api, &caller).await?;
    let overview = Overview::load(&state.api, &caller).await?;
    let text = caller.translations();
    let title = text.get("TabDashboard");
    let spoilers = shell.spoilers;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Home>
                    <div class="dashboard-cards">
                        <ServerCard info=overview.info tasks=overview.tasks.clone()/>
                        <RunningTasks tasks=overview.tasks/>
                        <Devices sessions=overview.sessions/>
                        <ActivityList title="HeaderActivity" entries=overview.activity/>
                        <ActivityList title="Alerts" entries=overview.alerts/>
                        <Paths storage=overview.storage/>
                        <section class="dashboard-card">
                            <h2>{text.get("FoxdenAbout")}</h2>
                            <AboutBlock facts=overview.about/>
                        </section>
                    </div>
                </DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}

/// The server's name and versions, and its buttons.
#[component]
fn ServerCard(info: SystemInfo, tasks: Vec<TaskInfo>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let scanning = tasks
        .iter()
        .any(|task| task.key.as_deref() == Some(SCAN_TASK_KEY) && task.state != TaskState::Idle);
    view! {
        <section class="dashboard-card">
            <h2>{text.get("TabServer")}</h2>
            <dl class="facts-list">
                <dt>{text.get("LabelServerName")}</dt>
                <dd>{info.server_name.unwrap_or_default()}</dd>
                <dt>{text.get("LabelServerVersion")}</dt>
                <dd>{info.version.unwrap_or_default()}</dd>
                <dt>{text.get("LabelWebVersion")}</dt>
                <dd>{format!("Foxden {}", env!("CARGO_PKG_VERSION"))}</dd>
            </dl>
            <div class="dashboard-actions">
                <form method="post" action="web/dashboard/scan" data-in-place="">
                    <button class="button" type="submit" disabled=scanning>{text.get("ButtonScanAllLibraries")}</button>
                </form>
                <Confirmed id="confirm-restart" action="web/dashboard/restart" label="Restart" question="MessageConfirmRestart"/>
                <Confirmed id="confirm-shutdown" action="web/dashboard/shutdown" label="ButtonShutdown" question="MessageConfirmShutdown"/>
            </div>
        </section>
    }
}

/// A button asking `question` in a popover before posting to `action`.
#[component]
fn Confirmed(
    id: &'static str,
    action: &'static str,
    label: &'static str,
    question: &'static str,
) -> impl IntoView {
    let text = expect_context::<Translations>();
    view! {
        <button class="button secondary" type="button" popovertarget=id>{text.get(label)}</button>
        <div class="menu confirm" id=id popover="auto">
            <p>{text.get(question)}</p>
            <form method="post" action=action>
                <button class="button danger" type="submit">{text.get(label)}</button>
                <button class="button secondary" type="button" popovertarget=id popovertargetaction="hide">{text.get("ButtonCancel")}</button>
            </form>
        </div>
    }
}

/// The tasks running now, with their progress.
#[component]
fn RunningTasks(tasks: Vec<TaskInfo>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let running: Vec<TaskInfo> = tasks
        .into_iter()
        .filter(|task| task.state == TaskState::Running)
        .collect();
    (!running.is_empty()).then(|| {
        view! {
            <section class="dashboard-card">
                <h2>{text.get("HeaderRunningTasks")}</h2>
                <ul class="dashboard-list">
                    {running.into_iter().map(|task| {
                        let percent = task.current_progress_percentage.unwrap_or(0.0);
                        view! {
                            <li>
                                <span>{task.name.unwrap_or_default()}</span>
                                <progress max="100" value=format!("{percent:.0}")></progress>
                                <span class="muted">{format!("{percent:.0}%")}</span>
                            </li>
                        }
                    }).collect_view()}
                </ul>
            </section>
        }
    })
}

/// The devices active lately: name, app, user and what plays.
#[component]
fn Devices(sessions: Vec<SessionInfoDto>) -> impl IntoView {
    let text = expect_context::<Translations>();
    view! {
        <section class="dashboard-card">
            <h2>{text.get("HeaderDevices")}</h2>
            <ul class="dashboard-list">
                {sessions.into_iter().map(|session| {
                    let app = [session.client.clone(), session.application_version.clone()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<String>>()
                        .join(" ");
                    let playing = session.now_playing_item.and_then(|item| item.name);
                    view! {
                        <li>
                            <strong>{session.device_name.unwrap_or_default()}</strong>
                            <span class="muted">{app}</span>
                            <span>{session.user_name.unwrap_or_default()}</span>
                            {playing.map(|name| view! { <span class="session-playing">{format!("▶ {name}")}</span> })}
                        </li>
                    }
                }).collect_view()}
            </ul>
        </section>
    }
}

/// Activity log entries under `title`, newest first.
#[component]
fn ActivityList(title: &'static str, entries: Vec<ActivityLogEntry>) -> impl IntoView {
    let text = expect_context::<Translations>();
    view! {
        <section class="dashboard-card">
            <h2>{text.get(title)}</h2>
            <ul class="dashboard-list">
                {entries.into_iter().map(|entry| {
                    let when = entry.date.into_datetime().format("%Y-%m-%d %H:%M").to_string();
                    view! {
                        <li>
                            <span>{entry.name}</span>
                            <span class="muted">{when}</span>
                            {entry.short_overview.map(|overview| view! { <span class="muted">{overview}</span> })}
                        </li>
                    }
                }).collect_view()}
            </ul>
        </section>
    }
}

/// The server's folders and their free space.
#[component]
fn Paths(storage: SystemStorageDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let folders = [
        ("LabelCache", storage.cache_folder),
        ("LabelImageCache", storage.image_cache_folder),
        ("LabelProgramData", storage.program_data_folder),
        ("LabelLogs", storage.log_folder),
        ("LabelMetadata", storage.internal_metadata_folder),
        ("LabelTranscodes", storage.transcoding_temp_folder),
        ("LabelWeb", storage.web_folder),
    ];
    view! {
        <section class="dashboard-card">
            <h2>{text.get("HeaderPaths")}</h2>
            <dl class="facts-list">
                {folders.into_iter().map(|(label, folder)| view! {
                    <dt>{text.get(label)}</dt>
                    <dd>{folder.path.clone()}<span class="muted">{space(&folder, text)}</span></dd>
                }).collect_view()}
            </dl>
        </section>
    }
}

/// " · 12.3 GB free of 100 GB", when the server knows.
fn space(folder: &FolderStorageDto, text: Translations) -> String {
    if folder.free_space < 0 || folder.used_space < 0 {
        return String::new();
    }
    let total = folder.free_space.saturating_add(folder.used_space);
    let line = text
        .get("FoxdenSpaceFree")
        .replace("{0}", &bytes(folder.free_space))
        .replace("{1}", &bytes(total));
    format!(" · {line}")
}

/// A size in bytes, in GB with one decimal (MB below one GB).
fn bytes(size: i64) -> String {
    const GIGABYTE: i64 = 1_000_000_000;
    const MEGABYTE: i64 = 1_000_000;
    if size >= GIGABYTE {
        let tenths = size / (GIGABYTE / 10);
        format!("{}.{} GB", tenths / 10, tenths % 10)
    } else {
        format!("{} MB", size / MEGABYTE)
    }
}

/// `POST /web/dashboard/scan`: starts "Scan Media Library".
pub async fn scan(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    admin_shell(&state.api, &caller).await?;
    let tasks: Vec<TaskInfo> = state.api.get(&caller, "/ScheduledTasks").await?;
    let id = tasks
        .into_iter()
        .find(|task| task.key.as_deref() == Some(SCAN_TASK_KEY))
        .and_then(|task| task.id);
    if let Some(id) = id {
        state
            .api
            .post_empty(&caller, &format!("/ScheduledTasks/Running/{id}"))
            .await?;
    }
    Ok(Redirect::to(&caller.base().web("dashboard")).into_response())
}

/// `POST /web/dashboard/restart`.
pub async fn restart(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    system_command(&state, &caller, &headers, "/System/Restart").await
}

/// `POST /web/dashboard/shutdown`.
pub async fn shutdown(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    system_command(&state, &caller, &headers, "/System/Shutdown").await
}

async fn system_command(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    path: &str,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    state.api.post_empty(caller, path).await?;
    Ok(Redirect::to(&caller.base().web("dashboard")).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_jellyfin_webs() {
        assert_eq!(bytes(12_345_678_901), "12.3 GB");
        assert_eq!(bytes(1_000_000_000), "1.0 GB");
        assert_eq!(bytes(250_000_000), "250 MB");
    }
}
