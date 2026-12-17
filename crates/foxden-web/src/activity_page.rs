//! The dashboard's activity log (`/web/dashboard/activity`), as
//! jellyfin-web's: every entry, newest first, a hundred to a page, with
//! its time, level, name, overview and type; all entries, the users'
//! (`hasUserId=true`) or the system's (`false`).

use axum::extract::Query;
use axum::extract::State;
use axum::response::Response;
use foxden_model::generated::objects::ActivityLogEntry;
use foxden_model::generated::objects::ActivityLogEntryQueryResult;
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
use crate::translations::Translations;
use crate::web_state::WebState;

/// Entries on a page.
const PAGE_SIZE: u32 = 100;

/// Which entries are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivityView {
    All,
    User,
    System,
}

impl ActivityView {
    const ALL: [Self; 3] = [Self::All, Self::User, Self::System];

    fn from_name(name: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|view| Some(view.name()) == name)
            .unwrap_or(Self::All)
    }

    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::User => "user",
            Self::System => "system",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::User => "LabelUser",
            Self::System => "LabelSystem",
        }
    }

    /// The query's filter.
    fn filter(self) -> &'static str {
        match self {
            Self::All => "",
            Self::User => "&hasUserId=true",
            Self::System => "&hasUserId=false",
        }
    }
}

/// The page asked for.
#[derive(Debug, Default, Deserialize)]
pub struct ActivityQuery {
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    start: u32,
}

/// `GET /web/dashboard/activity?view=&start=`.
pub async fn show(
    State(state): State<WebState>,
    Query(query): Query<ActivityQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let view = ActivityView::from_name(query.view.as_deref());
    let path = format!(
        "/System/ActivityLog/Entries?startIndex={}&limit={PAGE_SIZE}{}",
        query.start,
        view.filter()
    );
    let entries: ActivityLogEntryQueryResult = state.api.get(&caller, &path).await?;
    let text = caller.translations();
    let title = text.get("HeaderActivity");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let start = query.start;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Activity>
                    {view_tabs(view, text)}
                    {entry_table(entries.items, text)}
                    {pager(view, start, entries.total_record_count, text)}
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
        display,
    };
    Ok(page_shell::render(page, body))
}

fn view_tabs(current: ActivityView, text: Translations) -> impl IntoView + use<> {
    let tabs = ActivityView::ALL
        .into_iter()
        .map(|view| {
            let aria_current = (view == current).then_some("page");
            let href = format!("web/dashboard/activity?view={}", view.name());
            view! { <a class="tab" href=href aria-current=aria_current>{text.get(view.label())}</a> }
        })
        .collect_view();
    view! { <nav class="tabs">{tabs}</nav> }
}

fn entry_table(entries: Vec<ActivityLogEntry>, text: Translations) -> impl IntoView + use<> {
    let rows = entries
        .into_iter()
        .map(|entry| {
            let when = entry.date.into_datetime().format("%Y-%m-%d %H:%M:%S").to_string();
            view! {
                <tr>
                    <td class="muted">{when}</td>
                    <td>{entry.severity.as_str()}</td>
                    <td>{entry.name}</td>
                    <td class="muted">{entry.short_overview.or(entry.overview).unwrap_or_default()}</td>
                    <td class="muted">{entry.r#type}</td>
                </tr>
            }
        })
        .collect_view();
    view! {
        <div class="table-scroll">
        <table class="activity-table">
            <thead>
                <tr>
                    <th>{text.get("LabelTime")}</th>
                    <th>{text.get("LabelLevel")}</th>
                    <th>{text.get("LabelName")}</th>
                    <th>{text.get("LabelOverview")}</th>
                    <th>{text.get("LabelType")}</th>
                </tr>
            </thead>
            <tbody>{rows}</tbody>
        </table>
        </div>
    }
}

/// Previous and next page links.
fn pager(view: ActivityView, start: u32, total: i32, text: Translations) -> impl IntoView + use<> {
    let total = u32::try_from(total).unwrap_or(0);
    let link = |at: u32| format!("web/dashboard/activity?view={}&start={at}", view.name());
    let previous = (start > 0).then(|| {
        view! { <a class="button secondary" href=link(start.saturating_sub(PAGE_SIZE))>{text.get("Previous")}</a> }
    });
    let next = (start + PAGE_SIZE < total)
        .then(|| view! { <a class="button secondary" href=link(start + PAGE_SIZE)>{text.get("Next")}</a> });
    let shown = format!(
        "{}-{} / {total}",
        (start + 1).min(total),
        (start + PAGE_SIZE).min(total)
    );
    view! { <nav class="pager"><span>{shown}</span>{previous}{next}</nav> }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_filter_as_jellyfin_web() {
        assert_eq!(
            ActivityView::from_name(Some("user")).filter(),
            "&hasUserId=true"
        );
        assert_eq!(
            ActivityView::from_name(Some("system")).filter(),
            "&hasUserId=false"
        );
        assert_eq!(ActivityView::from_name(Some("junk")), ActivityView::All);
    }
}
