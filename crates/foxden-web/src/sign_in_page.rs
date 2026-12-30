//! The dashboard's sign-in providers (`/web/dashboard/signin`, our pages,
//! ADR 0063): every LDAP and OIDC provider with Edit, Enable or Disable
//! and Delete (asked first), and links adding one of each kind. A
//! provider's page (`/web/dashboard/signin/{id}`, or `new/{kind}`) edits
//! its name, state, settings and secret (never shown: left blank, it is
//! kept), and tests the saved settings: the connection, or a name looked
//! up. Forms post to the page's own address; refusals come back with the
//! server's reasons and the form as posted (answers are not stored).

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;

use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A provider as `/foxden/AuthProviders` answers it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Provider {
    /// Its id (a GUID).
    pub id: String,
    /// `Ldap` or `Oidc`.
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    /// The kind's settings, defaults filled in.
    pub settings: Value,
    /// Whether a secret is set (it is never answered).
    pub has_secret: bool,
    /// The passwords a change gave the provider's users (turned off).
    #[serde(default)]
    pub given_passwords: Vec<GivenPassword>,
}

/// A local password given to a provider's user when it was turned off or
/// removed, shown once.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GivenPassword {
    pub user_name: String,
    pub password: String,
}

/// A removal's answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Removal {
    given_passwords: Vec<GivenPassword>,
}

/// A provider as posted to `/foxden/AuthProviders`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct ProviderBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    name: String,
    enabled: bool,
    settings: Value,
    /// Absent: kept; empty: removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
}

/// A change of state posted to `/foxden/AuthProviders/{id}`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct EnabledChange {
    enabled: bool,
}

/// A test's body.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct TestBody {
    username: Option<String>,
}

/// A test's outcome as `/foxden/AuthProviders/{id}/Test` answers it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TestResult {
    success: bool,
    message: String,
    entry: Option<TestEntry>,
    #[serde(default)]
    provider: Option<TestProvider>,
}

/// What an OpenID Connect provider's test found.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TestProvider {
    issuer: String,
    key_count: usize,
    has_userinfo: bool,
}

/// An entry a test found.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TestEntry {
    dn: String,
    subject: String,
    username: String,
    groups: Vec<String>,
}

/// What a setting holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Text,
    Switch,
    /// Words separated by spaces, stored as a list.
    Words,
}

/// One setting of a kind's form.
struct Field {
    /// The setting's name in `Settings`.
    key: &'static str,
    label: &'static str,
    hint: Option<&'static str>,
    kind: FieldKind,
}

const fn field(
    key: &'static str,
    label: &'static str,
    hint: Option<&'static str>,
    kind: FieldKind,
) -> Field {
    Field {
        key,
        label,
        hint,
        kind,
    }
}

const LDAP_FIELDS: [Field; 11] = [
    field(
        "Url",
        "FoxdenLdapUrl",
        Some("FoxdenLdapUrlHint"),
        FieldKind::Text,
    ),
    field("StartTls", "FoxdenLdapStartTls", None, FieldKind::Switch),
    field(
        "AllowPlaintext",
        "FoxdenLdapAllowPlaintext",
        Some("FoxdenLdapAllowPlaintextHint"),
        FieldKind::Switch,
    ),
    field(
        "BindDn",
        "FoxdenLdapBindDn",
        Some("FoxdenLdapBindDnHint"),
        FieldKind::Text,
    ),
    field("BaseDn", "FoxdenLdapBaseDn", None, FieldKind::Text),
    field(
        "UserFilter",
        "FoxdenLdapUserFilter",
        Some("FoxdenLdapUserFilterHint"),
        FieldKind::Text,
    ),
    field(
        "UsernameAttribute",
        "FoxdenLdapUsernameAttribute",
        None,
        FieldKind::Text,
    ),
    field(
        "SubjectAttribute",
        "FoxdenLdapSubjectAttribute",
        Some("FoxdenLdapSubjectAttributeHint"),
        FieldKind::Text,
    ),
    field(
        "AllowedGroup",
        "FoxdenAllowedGroup",
        Some("FoxdenAllowedGroupHint"),
        FieldKind::Text,
    ),
    field(
        "AdminGroup",
        "FoxdenAdminGroup",
        Some("FoxdenAdminGroupHint"),
        FieldKind::Text,
    ),
    field(
        "CreateUsers",
        "FoxdenCreateUsers",
        Some("FoxdenCreateUsersHint"),
        FieldKind::Switch,
    ),
];

const OIDC_FIELDS: [Field; 9] = [
    field(
        "Issuer",
        "FoxdenOidcIssuer",
        Some("FoxdenOidcIssuerHint"),
        FieldKind::Text,
    ),
    field("ClientId", "FoxdenOidcClientId", None, FieldKind::Text),
    field(
        "RedirectUri",
        "FoxdenOidcRedirectUri",
        Some("FoxdenOidcRedirectUriHint"),
        FieldKind::Text,
    ),
    field(
        "Scopes",
        "FoxdenOidcScopes",
        Some("FoxdenOidcScopesHint"),
        FieldKind::Words,
    ),
    field(
        "UsernameClaim",
        "FoxdenOidcUsernameClaim",
        None,
        FieldKind::Text,
    ),
    field(
        "GroupsClaim",
        "FoxdenOidcGroupsClaim",
        None,
        FieldKind::Text,
    ),
    field(
        "AllowedGroup",
        "FoxdenAllowedGroup",
        Some("FoxdenAllowedGroupHint"),
        FieldKind::Text,
    ),
    field(
        "AdminGroup",
        "FoxdenAdminGroup",
        Some("FoxdenAdminGroupHint"),
        FieldKind::Text,
    ),
    field(
        "CreateUsers",
        "FoxdenCreateUsers",
        Some("FoxdenCreateUsersHint"),
        FieldKind::Switch,
    ),
];

/// The kind's form fields; `None` for an unknown kind.
fn fields_of(kind: &str) -> Option<&'static [Field]> {
    match kind.to_ascii_lowercase().as_str() {
        "ldap" => Some(&LDAP_FIELDS),
        "oidc" => Some(&OIDC_FIELDS),
        _ => None,
    }
}

/// `GET /web/dashboard/signin`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    list_page(&state, &caller, shell, Vec::new()).await
}

/// The providers' list, with the passwords just `given` above it.
async fn list_page(
    state: &WebState,
    caller: &Caller,
    shell: ShellData,
    given: Vec<GivenPassword>,
) -> Result<Response, PageError> {
    let providers: Vec<Provider> = state.api.get(caller, "/foxden/AuthProviders").await?;
    let text = caller.translations();
    let content = move || {
        let mut rows = Vec::new();
        for provider in providers {
            rows.push(provider_row(provider, text));
        }
        let given = (!given.is_empty()).then(|| given_passwords(given, text));
        view! {
            {given}
            <p class="settings-hint">{text.get("FoxdenSignInHelp")}</p>
            <div class="dashboard-actions">
                <a class="button" href="web/dashboard/signin/new/ldap">{text.get("FoxdenAddLdap")}</a>
                <a class="button" href="web/dashboard/signin/new/oidc">{text.get("FoxdenAddOidc")}</a>
            </div>
            <table class="activity-table">
                <thead>
                    <tr>
                        <th>{text.get("LabelName")}</th>
                        <th>{text.get("FoxdenKind")}</th>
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
        text.get("FoxdenSignIn"),
        DashboardPage::SignIn,
        content,
    ))
}

/// The passwords given to a provider's users, to pass on.
fn given_passwords(given: Vec<GivenPassword>, text: Translations) -> impl IntoView + use<> {
    let rows: Vec<_> = given
        .into_iter()
        .map(|given| {
            view! {
                <tr>
                    <td>{given.user_name}</td>
                    <td><code>{given.password}</code></td>
                </tr>
            }
        })
        .collect();
    view! {
        <div class="settings-hint" role="status">
            <p>{text.get("FoxdenGivenPasswords")}</p>
            <table class="activity-table">
                <thead>
                    <tr>
                        <th>{text.get("LabelUser")}</th>
                        <th>{text.get("LabelPassword")}</th>
                    </tr>
                </thead>
                <tbody>{rows}</tbody>
            </table>
        </div>
    }
}

/// One provider and its buttons, each named with the provider.
fn provider_row(provider: Provider, text: Translations) -> impl IntoView + use<> {
    let base = format!("web/dashboard/signin/{}", provider.id);
    let confirm = format!("delete-provider-{}", provider.id);
    let (toggle, toggle_label) = if provider.enabled {
        ("disable", "FoxdenDisable")
    } else {
        ("enable", "FoxdenEnable")
    };
    let named = |label: &'static str| format!("{} {}", text.get(label), provider.name);
    let edit_name = named("Edit");
    let toggle_name = named(toggle_label);
    let delete_name = named("Delete");
    let state = (!provider.enabled).then(|| {
        view! { " "<span class="muted">"("{text.get("FoxdenDisabled")}")"</span> }
    });
    view! {
        <tr>
            <td>{provider.name}{state}</td>
            <td>{provider.kind.to_uppercase()}</td>
            <td>
                <a class="button secondary" href=base.clone() aria-label=edit_name>{text.get("Edit")}</a>
                <form method="post" action=format!("{base}/{toggle}") data-in-place="" class="inline-form">
                    <button class="button secondary" type="submit" aria-label=toggle_name>{text.get(toggle_label)}</button>
                </form>
                <button class="button secondary" type="button" popovertarget=confirm.clone() aria-label=delete_name>{text.get("Delete")}</button>
                <div class="menu confirm" id=confirm popover="auto">
                    <p><strong>{text.get("FoxdenDeleteProvider")}</strong></p>
                    <form method="post" action=format!("{base}/delete") data-in-place="">
                        <button class="button danger" type="submit">{text.get("Delete")}</button>
                    </form>
                </div>
            </td>
        </tr>
    }
}

/// `POST /web/dashboard/signin/{id}/{action}`: `enable`, `disable` or
/// `delete`; the list again, with the passwords given to the provider's
/// users when there are any.
pub async fn act(
    State(state): State<WebState>,
    Path((id, action)): Path<(String, String)>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/foxden/AuthProviders/{id}");
    let given = match action.as_str() {
        "enable" | "disable" => {
            let change = EnabledChange {
                enabled: action == "enable",
            };
            let provider: Provider = state.api.post(&caller, &path, &change).await?;
            provider.given_passwords
        }
        "delete" => {
            let removal: Removal = state.api.delete_answered(&caller, &path).await?;
            removal.given_passwords
        }
        _ => return Ok(StatusCode::NOT_FOUND.into_response()),
    };
    // Passwords given are shown here, once; else back to the list.
    if given.is_empty() {
        return Ok(Redirect::to(&caller.base().web("dashboard/signin")).into_response());
    }
    list_page(&state, &caller, shell, given).await
}

/// What a provider's page says above its form.
enum Notice {
    Saved,
    Refused(Vec<String>),
    Tested(TestResult),
}

/// A provider's page: the stored one, or a new one of a kind.
struct Editing {
    /// `None` for a new provider.
    id: Option<String>,
    kind: String,
    name: String,
    enabled: bool,
    settings: Value,
    has_secret: bool,
    /// The page's title: the stored name.
    title: String,
}

impl Editing {
    fn from_provider(provider: Provider) -> Self {
        Self {
            id: Some(provider.id),
            kind: provider.kind,
            title: provider.name.clone(),
            name: provider.name,
            enabled: provider.enabled,
            settings: provider.settings,
            has_secret: provider.has_secret,
        }
    }

    /// The page's own address.
    fn action(&self) -> String {
        match &self.id {
            Some(id) => format!("web/dashboard/signin/{id}"),
            None => format!(
                "web/dashboard/signin/new/{}",
                self.kind.to_ascii_lowercase()
            ),
        }
    }
}

/// `?saved=` after a save.
#[derive(Debug, Default, Deserialize)]
pub struct Outcome {
    /// Present after a save.
    #[serde(default)]
    saved: Option<String>,
}

/// `GET /web/dashboard/signin/{id}`.
pub async fn show_provider(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(outcome): Query<Outcome>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let provider: Provider = state
        .api
        .get(&caller, &format!("/foxden/AuthProviders/{id}"))
        .await?;
    let notice = outcome.saved.map(|_| Notice::Saved);
    Ok(render_provider(
        &state,
        &caller,
        shell,
        Editing::from_provider(provider),
        notice,
    ))
}

/// `GET /web/dashboard/signin/new/{kind}`: a new provider's form, its
/// settings' defaults filled in by the server's answer once saved.
pub async fn show_new(
    State(state): State<WebState>,
    Path(kind): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if fields_of(&kind).is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let editing = Editing {
        id: None,
        settings: new_settings(&kind),
        kind,
        name: String::new(),
        enabled: false,
        has_secret: false,
        title: String::new(),
    };
    Ok(render_provider(&state, &caller, shell, editing, None))
}

/// Whether provider kind `kind` (as the server writes it, any case) is
/// LDAP; the other kind is OpenID Connect.
fn is_ldap(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("ldap")
}

/// The defaults of a new provider's settings, as the server fills them.
fn new_settings(kind: &str) -> Value {
    if is_ldap(kind) {
        serde_json::json!({
            "UserFilter": "(uid={username})",
            "UsernameAttribute": "uid",
            "SubjectAttribute": "entryUUID",
        })
    } else {
        serde_json::json!({
            "Scopes": ["openid", "profile"],
            "UsernameClaim": "preferred_username",
            "GroupsClaim": "groups",
        })
    }
}

fn render_provider(
    state: &WebState,
    caller: &Caller,
    shell: ShellData,
    editing: Editing,
    notice: Option<Notice>,
) -> Response {
    let text = caller.translations();
    let title = match (&editing.id, &editing.title) {
        (Some(_), title) => title.clone(),
        (None, _) if is_ldap(&editing.kind) => text.get("FoxdenAddLdap").to_owned(),
        (None, _) => text.get("FoxdenAddOidc").to_owned(),
    };
    let content = move || {
        let notice = notice.map(|notice| notice_view(notice, text));
        let test = editing
            .id
            .is_some()
            .then(|| test_form(&editing.action(), is_ldap(&editing.kind), text));
        let form = provider_form(&editing, text);
        view! {
            {notice}
            {form}
            {test}
            <p><a href="web/dashboard/signin">{text.get("FoxdenAllProviders")}</a></p>
        }
    };
    let mut response =
        dashboard_page::render_page(state, caller, shell, &title, DashboardPage::SignIn, content);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn notice_view(notice: Notice, text: Translations) -> impl IntoView + use<> {
    match notice {
        Notice::Saved => {
            view! { <p class="settings-hint" role="status">{text.get("SettingsSaved")}</p> }
                .into_any()
        }
        Notice::Refused(problems) => {
            let mut items = Vec::new();
            for problem in problems {
                items.push(view! { <li>{problem}</li> });
            }
            view! {
                <div class="settings-hint" role="alert">
                    <p>{text.get("FoxdenProviderRefused")}</p>
                    <ul>{items}</ul>
                    <p>{text.get("FoxdenSecretAgain")}</p>
                </div>
            }
            .into_any()
        }
        Notice::Tested(result) => test_view(result, text).into_any(),
    }
}

fn test_view(result: TestResult, text: Translations) -> impl IntoView + use<> {
    if !result.success {
        return view! {
            <p class="settings-hint" role="alert">{text.format("FoxdenTestFailed", &result.message)}</p>
        }
        .into_any();
    }
    if let Some(provider) = result.provider {
        let userinfo = text.get(if provider.has_userinfo {
            "FoxdenUserinfoYes"
        } else {
            "FoxdenUserinfoNo"
        });
        return view! {
            <dl class="settings-hint test-entry" role="status">
                <dt>{text.get("FoxdenOidcIssuer")}</dt><dd><code>{provider.issuer}</code></dd>
                <dt>{text.get("FoxdenSigningKeys")}</dt><dd>{provider.key_count}</dd>
                <dt>{text.get("FoxdenUserinfo")}</dt><dd>{userinfo}</dd>
            </dl>
        }
        .into_any();
    }
    let Some(entry) = result.entry else {
        return view! { <p class="settings-hint" role="status">{text.get("FoxdenTestConnected")}</p> }
            .into_any();
    };
    let groups = if entry.groups.is_empty() {
        text.get("FoxdenNoGroups").to_owned()
    } else {
        entry.groups.join("; ")
    };
    view! {
        <dl class="settings-hint test-entry" role="status">
            <dt>{text.get("FoxdenDn")}</dt><dd><code>{entry.dn}</code></dd>
            <dt>{text.get("LabelUsername")}</dt><dd>{entry.username}</dd>
            <dt>{text.get("FoxdenSubject")}</dt><dd><code>{entry.subject}</code></dd>
            <dt>{text.get("FoxdenGroups")}</dt><dd>{groups}</dd>
        </dl>
    }
    .into_any()
}

/// The provider's form: name, state, the kind's settings, the secret.
fn provider_form(editing: &Editing, text: Translations) -> impl IntoView + use<> {
    let fields = fields_of(&editing.kind).unwrap_or_default();
    let mut inputs = Vec::new();
    for field in fields {
        inputs.push(setting_input(field, editing.settings.get(field.key), text));
    }
    let secret_label = if is_ldap(&editing.kind) {
        "FoxdenLdapBindPassword"
    } else {
        "FoxdenOidcClientSecret"
    };
    let secret_hint = text.get(if editing.has_secret {
        "FoxdenSecretKept"
    } else {
        "FoxdenSecretNone"
    });
    let clear = editing.has_secret.then(|| {
        view! {
            <label class="settings-toggle">
                <input type="checkbox" name="clear-secret"/>
                {text.get("FoxdenRemoveSecret")}
            </label>
        }
    });
    view! {
        <form class="settings-form config-form" method="post" action=editing.action() data-in-place="">
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" required="" maxlength="200" value=editing.name.clone()/>
            </label>
            <label class="settings-toggle">
                <input type="checkbox" name="enabled" checked=editing.enabled/>
                {text.get("FoxdenEnabled")}
            </label>
            {inputs}
            <label class="settings-field">
                {text.get(secret_label)}
                <input class="text-field" type="password" name="secret" maxlength="4096" autocomplete="new-password"/>
                <span class="settings-hint">{secret_hint}</span>
            </label>
            {clear}
            <button class="button" type="submit" name="save" value="true" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
        </form>
    }
}

/// One setting's input, holding `value`.
fn setting_input(field: &'static Field, value: Option<&Value>, text: Translations) -> AnyView {
    let hint = field
        .hint
        .map(|hint| view! { <span class="settings-hint">{text.get(hint)}</span> });
    match field.kind {
        FieldKind::Switch => {
            let checked = value.and_then(Value::as_bool).unwrap_or(false);
            view! {
                <label class="settings-toggle">
                    <input type="checkbox" name=field.key checked=checked/>
                    {text.get(field.label)}
                </label>
                {hint}
            }
            .into_any()
        }
        FieldKind::Text | FieldKind::Words => {
            let shown = match value {
                Some(Value::String(value)) => value.clone(),
                Some(Value::Array(words)) => {
                    let mut parts = Vec::new();
                    for word in words {
                        parts.extend(word.as_str().map(str::to_owned));
                    }
                    parts.join(" ")
                }
                _ => String::new(),
            };
            view! {
                <label class="settings-field">
                    {text.get(field.label)}
                    <input class="text-field" type="text" name=field.key maxlength="2048" autocomplete="off" value=shown/>
                    {hint}
                </label>
            }
            .into_any()
        }
    }
}

/// Testing the saved settings: the connection, or (LDAP) a name looked up.
fn test_form(action: &str, is_ldap: bool, text: Translations) -> impl IntoView + use<> {
    let hint = text.get(if is_ldap {
        "FoxdenTestHint"
    } else {
        "FoxdenTestOidcHint"
    });
    let username = is_ldap.then(|| {
        view! {
            <label class="settings-field">
                {text.get("LabelUsername")}
                <input class="text-field" type="text" name="username" maxlength="512" autocomplete="off"/>
            </label>
        }
    });
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            <h2>{text.get("FoxdenTest")}</h2>
            <p class="settings-hint">{hint}</p>
            {username}
            <button class="button secondary" type="submit" name="test" value="true">{text.get("FoxdenTest")}</button>
        </form>
    }
}

/// `POST /web/dashboard/signin/{id}`: saves, or (`test`) tests.
pub async fn post_provider(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/foxden/AuthProviders/{id}");
    let stored: Provider = state.api.get(&caller, &path).await?;
    let form = PostedForm::parse(&body);
    if form.has("test") {
        let notice = test_provider(&state, &caller, &path, &form).await?;
        let editing = Editing::from_provider(stored);
        return Ok(render_provider(
            &state,
            &caller,
            shell,
            editing,
            Some(notice),
        ));
    }
    let body = posted_body(&stored.kind, &form, None);
    match state
        .api
        .post_or_problems::<_, Provider>(&caller, &path, &body)
        .await?
    {
        // Turned off: the passwords given are shown, once.
        Ok(saved) if !saved.given_passwords.is_empty() => {
            list_page(&state, &caller, shell, saved.given_passwords).await
        }
        Ok(_) => {
            let back = format!("dashboard/signin/{id}?saved=1");
            Ok(Redirect::to(&caller.base().web(&back)).into_response())
        }
        Err(problems) => {
            let editing = Editing {
                has_secret: stored.has_secret,
                title: stored.name,
                ..posted_editing(Some(id), stored.kind, body)
            };
            let mut response = render_provider(
                &state,
                &caller,
                shell,
                editing,
                Some(Notice::Refused(problems)),
            );
            *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(response)
        }
    }
}

/// Tests the provider at `path` (its saved settings) as `form` asks.
async fn test_provider(
    state: &WebState,
    caller: &Caller,
    path: &str,
    form: &PostedForm,
) -> Result<Notice, PageError> {
    let test = TestBody {
        username: form.text("username"),
    };
    let result: TestResult = state
        .api
        .post(caller, &format!("{path}/Test"), &test)
        .await?;
    Ok(Notice::Tested(result))
}

/// `POST /web/dashboard/signin/new/{kind}`: adds the provider.
pub async fn post_new(
    State(state): State<WebState>,
    Path(kind): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    if fields_of(&kind).is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    let body = posted_body(&kind, &form, Some(kind.clone()));
    match state
        .api
        .post_or_problems::<_, Provider>(&caller, "/foxden/AuthProviders", &body)
        .await?
    {
        Ok(created) => {
            let back = format!("dashboard/signin/{}?saved=1", created.id);
            Ok(Redirect::to(&caller.base().web(&back)).into_response())
        }
        Err(problems) => {
            let editing = posted_editing(None, kind, body);
            let mut response = render_provider(
                &state,
                &caller,
                shell,
                editing,
                Some(Notice::Refused(problems)),
            );
            *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(response)
        }
    }
}

/// The form as the server takes it; `kind` given for a new provider.
fn posted_body(kind: &str, form: &PostedForm, new_kind: Option<String>) -> ProviderBody {
    let mut settings = Map::new();
    for field in fields_of(kind).unwrap_or_default() {
        let value = match field.kind {
            FieldKind::Switch => Value::Bool(form.has(field.key)),
            FieldKind::Text => Value::String(form.text(field.key).unwrap_or_default()),
            FieldKind::Words => {
                let mut words = Vec::new();
                for word in form.text(field.key).unwrap_or_default().split_whitespace() {
                    words.push(Value::String(word.to_owned()));
                }
                Value::Array(words)
            }
        };
        settings.insert(field.key.to_owned(), value);
    }
    let secret = if form.has("clear-secret") {
        Some(String::new())
    } else {
        form.value("secret")
            .filter(|secret| !secret.is_empty())
            .map(str::to_owned)
    };
    ProviderBody {
        kind: new_kind,
        name: form.text("name").unwrap_or_default(),
        enabled: form.has("enabled"),
        settings: Value::Object(settings),
        secret,
    }
}

/// A refused form shown again as posted (the secret never).
fn posted_editing(id: Option<String>, kind: String, body: ProviderBody) -> Editing {
    Editing {
        id,
        kind,
        name: body.name,
        enabled: body.enabled,
        settings: body.settings,
        has_secret: false,
        title: String::new(),
    }
}
