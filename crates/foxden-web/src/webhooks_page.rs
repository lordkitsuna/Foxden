//! The dashboard's webhooks (`/web/dashboard/webhooks`, our page, ADR
//! 0061): every webhook with its address, events and state, Test,
//! Enable or Disable and Delete (asked first); a form adding one. The
//! form and Test post to the page's own address, which answers with the
//! page: a new secret shown once, a test delivery's outcome, or the
//! form kept with what the server refused (never stored by the browser).

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A webhook as `/foxden/Webhooks` answers it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Webhook {
    id: String,
    name: String,
    url: String,
    secret: Option<String>,
    event_types: Vec<String>,
    enabled: bool,
}

/// A new webhook as posted to `/foxden/Webhooks`, and as the form holds it.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Draft {
    name: String,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    event_types: Vec<String>,
}

/// A change of state posted to `/foxden/Webhooks/{id}` (other settings kept).
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct EnabledChange {
    enabled: bool,
}

/// A test delivery's outcome as `/foxden/Webhooks/{id}/Test` answers it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TestResult {
    status_code: Option<u16>,
    error: Option<String>,
}

/// What the page reports above the form.
enum Notice {
    /// The new webhook's secret, shown once.
    Secret { name: String, secret: String },
    /// A test delivery's outcome.
    Tested { name: String, result: TestResult },
    /// The server refused the form's settings.
    Refused,
}

/// `GET /web/dashboard/webhooks`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    render(&state, &caller, None, Draft::default()).await
}

/// The page, `notice` above the form, the form holding `draft`.
async fn render(
    state: &WebState,
    caller: &Caller,
    notice: Option<Notice>,
    draft: Draft,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, caller).await?;
    let webhooks: Vec<Webhook> = state.api.get(caller, "/foxden/Webhooks").await?;
    let types: Vec<String> = state.api.get(caller, "/foxden/Events/Types").await?;
    let text = caller.translations();
    let content = move || {
        let notice = notice.map(|notice| notice_view(notice, text));
        let mut rows = Vec::new();
        for webhook in webhooks {
            rows.push(webhook_row(webhook, text));
        }
        let form = add_form(types, draft, text);
        view! {
            <p class="settings-hint">{text.get("FoxdenWebhooksHelp")}</p>
            {notice}
            {form}
            <table class="activity-table">
                <thead>
                    <tr>
                        <th>{text.get("LabelName")}</th>
                        <th>{text.get("FoxdenUrl")}</th>
                        <th>{text.get("FoxdenEvents")}</th>
                        <th><span class="visually-hidden">{text.get("FoxdenActions")}</span></th>
                    </tr>
                </thead>
                <tbody>{rows}</tbody>
            </table>
        }
    };
    Ok(dashboard_page::render_page(
        state,
        caller,
        shell,
        text.get("FoxdenWebhooks"),
        DashboardPage::Webhooks,
        content,
    ))
}

/// The form adding a webhook, holding `draft`, with a box per event type.
fn add_form(types: Vec<String>, draft: Draft, text: Translations) -> impl IntoView + use<> {
    let mut choices = Vec::new();
    for event_type in types {
        let checked = draft.event_types.contains(&event_type);
        choices.push(view! {
            <label class="settings-toggle">
                <input type="checkbox" name="type" value=event_type.clone() checked=checked/>
                {event_type}
            </label>
        });
    }
    view! {
        <form class="settings-form config-form" method="post" action="web/dashboard/webhooks" data-in-place="">
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" required="" maxlength="200" value=draft.name/>
            </label>
            <label class="settings-field">
                {text.get("FoxdenUrl")}
                <input class="text-field" type="url" name="url" required="" maxlength="2048" pattern="https?://.+" placeholder="https://" value=draft.url/>
            </label>
            <label class="settings-field">
                {text.get("FoxdenWebhookSecret")}
                <input class="text-field" type="text" name="secret" minlength="16" maxlength="512" autocomplete="off" value=draft.secret/>
                <span class="settings-hint">{text.get("FoxdenWebhookSecretHint")}</span>
            </label>
            <fieldset class="settings-field event-types">
                <legend>{text.get("FoxdenEvents")}</legend>
                <span class="settings-hint">{text.get("FoxdenEventsHint")}</span>
                <div class="event-type-choices">{choices}</div>
            </fieldset>
            <button class="button" type="submit">{text.get("Add")}</button>
        </form>
    }
}

fn notice_view(notice: Notice, text: Translations) -> impl IntoView + use<> {
    match notice {
        Notice::Secret { name, secret } => view! {
            <p class="settings-hint" role="status">
                {text.format("FoxdenWebhookSecretShown", &name)}" "<code>{secret}</code>
            </p>
        }
        .into_any(),
        Notice::Tested { name, result } => {
            let outcome = match (result.status_code, result.error) {
                (Some(status), _) => text.format("FoxdenWebhookTestAnswered", &status.to_string()),
                (None, Some(error)) if !error.is_empty() => {
                    text.format("FoxdenWebhookTestFailed", &error)
                }
                (None, _) => text.get("FoxdenWebhookTestNoAnswer").to_owned(),
            };
            view! { <p class="settings-hint" role="status"><strong>{name}</strong>": "{outcome}</p> }
                .into_any()
        }
        Notice::Refused => view! {
            <p class="settings-hint" role="alert">{text.get("FoxdenWebhookRefused")}</p>
        }
        .into_any(),
    }
}

/// One webhook and its buttons, each named with the webhook.
fn webhook_row(webhook: Webhook, text: Translations) -> impl IntoView + use<> {
    let base = format!("web/dashboard/webhooks/{}", webhook.id);
    let confirm = format!("delete-webhook-{}", webhook.id);
    let events = if webhook.event_types.is_empty() {
        text.get("FoxdenAllEvents").to_owned()
    } else {
        webhook.event_types.join(", ")
    };
    let (toggle, toggle_label) = if webhook.enabled {
        ("disable", "FoxdenDisable")
    } else {
        ("enable", "FoxdenEnable")
    };
    let named = |label: &'static str| format!("{} {}", text.get(label), webhook.name);
    let test_name = named("FoxdenTest");
    let toggle_name = named(toggle_label);
    let delete_name = named("Delete");
    let state = (!webhook.enabled).then(|| {
        view! { " "<span class="muted">"("{text.get("FoxdenDisabled")}")"</span> }
    });
    view! {
        <tr>
            <td>{webhook.name}{state}</td>
            <td><code>{webhook.url}</code></td>
            <td class="muted">{events}</td>
            <td>
                <form method="post" action="web/dashboard/webhooks" data-in-place="" class="inline-form">
                    <input type="hidden" name="test" value=webhook.id/>
                    <button class="button secondary" type="submit" aria-label=test_name>{text.get("FoxdenTest")}</button>
                </form>
                <form method="post" action=format!("{base}/{toggle}") data-in-place="" class="inline-form">
                    <button class="button secondary" type="submit" aria-label=toggle_name>{text.get(toggle_label)}</button>
                </form>
                <button class="button secondary" type="button" popovertarget=confirm.clone() aria-label=delete_name>{text.get("Delete")}</button>
                <div class="menu confirm" id=confirm popover="auto">
                    <p><strong>{text.get("FoxdenDeleteWebhook")}</strong></p>
                    <form method="post" action=format!("{base}/delete") data-in-place="">
                        <button class="button danger" type="submit">{text.get("Delete")}</button>
                    </form>
                </div>
            </td>
        </tr>
    }
}

/// `POST /web/dashboard/webhooks`: `test` (a webhook's id) tests it;
/// otherwise `name`, `url`, `secret` and `type`... add one. Answered
/// with the page, which the browser must not keep (it may hold a secret).
pub async fn post(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let mut response = match form.text("test") {
        Some(id) => test(&state, &caller, &id).await?,
        None => create(&state, &caller, &form).await?,
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn test(state: &WebState, caller: &Caller, id: &str) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    let webhooks: Vec<Webhook> = state.api.get(caller, "/foxden/Webhooks").await?;
    let Some(webhook) = webhooks.into_iter().find(|webhook| webhook.id == id) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let path = format!("/foxden/Webhooks/{id}/Test");
    let result: TestResult = state.api.post(caller, &path, &()).await?;
    let notice = Notice::Tested {
        name: webhook.name,
        result,
    };
    render(state, caller, Some(notice), Draft::default()).await
}

async fn create(
    state: &WebState,
    caller: &Caller,
    form: &PostedForm,
) -> Result<Response, PageError> {
    let mut event_types = Vec::new();
    for event_type in form.values("type") {
        event_types.push(event_type.to_owned());
    }
    let draft = Draft {
        name: form.text("name").unwrap_or_default(),
        url: form.text("url").unwrap_or_default(),
        secret: form.text("secret"),
        event_types,
    };
    dashboard_page::admin_shell(&state.api, caller).await?;
    match state
        .api
        .post::<_, Webhook>(caller, "/foxden/Webhooks", &draft)
        .await
    {
        Ok(created) => {
            let notice = created.secret.map(|secret| Notice::Secret {
                name: created.name,
                secret,
            });
            render(state, caller, notice, Draft::default()).await
        }
        Err(ApiFailure::Status(StatusCode::BAD_REQUEST)) => {
            let mut response = render(state, caller, Some(Notice::Refused), draft).await?;
            *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(response)
        }
        Err(failure) => Err(failure.into()),
    }
}

/// `POST /web/dashboard/webhooks/{id}/{action}`: `enable`, `disable` or
/// `delete`.
pub async fn act(
    State(state): State<WebState>,
    Path((id, action)): Path<(String, String)>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/foxden/Webhooks/{id}");
    match action.as_str() {
        "enable" | "disable" => {
            let change = EnabledChange {
                enabled: action == "enable",
            };
            state
                .api
                .post_ignoring_answer(&caller, &path, &change)
                .await?;
        }
        "delete" => state.api.delete(&caller, &path).await?,
        _ => return Ok(StatusCode::NOT_FOUND.into_response()),
    }
    Ok(Redirect::to(&caller.base().web("dashboard/webhooks")).into_response())
}
