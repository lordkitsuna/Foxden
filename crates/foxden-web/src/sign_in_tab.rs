//! A user's Sign-in tab (`/web/dashboard/users/{id}/signin`, ADR 0063):
//! the identities the user is linked to, each with an unlink form that
//! sets their local password from then on, and a form linking one (a
//! directory name looked up, or a permanent id).

use axum::http::StatusCode;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::posted_form::PostedForm;
use crate::sign_in_page::Provider;
use crate::translations::Translations;

/// Jellyfin's default authentication provider: the local password.
const DEFAULT_PROVIDER: &str =
    "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

/// An identity as `/foxden/Users/{id}/Identities` answers it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Identity {
    provider_id: String,
    provider_name: String,
    subject: String,
}

/// A link as posted.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct LinkBody {
    provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
}

/// An unlink as posted.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct UnlinkBody {
    new_pw: String,
}

/// What the tab shows.
pub struct SignInTab {
    identities: Vec<Identity>,
    providers: Vec<Provider>,
    /// The policy's `AuthenticationProviderId`.
    user_provider: String,
}

/// Whether a user whose policy names `provider` signs in with a local
/// password (otherwise a sign-in provider keeps it).
pub fn uses_local_password(provider: &str) -> bool {
    provider.is_empty() || provider.eq_ignore_ascii_case(DEFAULT_PROVIDER)
}

/// The tab's identities and the providers to link to.
pub async fn load(
    api: &ApiClient,
    caller: &Caller,
    id: &str,
    user_provider: String,
) -> Result<SignInTab, ApiFailure> {
    let identities = api
        .get(caller, &format!("/foxden/Users/{id}/Identities"))
        .await?;
    let providers = api.get(caller, "/foxden/AuthProviders").await?;
    Ok(SignInTab {
        identities,
        providers,
        user_provider,
    })
}

/// The message key for a sign-in save's outcome (`?saved=`).
pub fn message_key(saved: &str) -> Option<&'static str> {
    Some(match saved {
        "linked" => "FoxdenLinked",
        "unlinked" => "FoxdenUnlinked",
        "link-refused" => "FoxdenLinkRefused",
        "link-conflict" => "FoxdenLinkConflict",
        "directory-down" => "FoxdenDirectoryDown",
        "unlink-refused" => "FoxdenUnlinkRefused",
        _ => return None,
    })
}

/// The tab: identities with their unlink forms, then the link form.
pub fn render(tab: SignInTab, action: &str, text: Translations) -> impl IntoView + use<> {
    let mut rows = Vec::new();
    // A provider the user signs in through without an identity (deleted,
    // or not linked yet): it can be left for a local password too.
    let unlinked = !uses_local_password(&tab.user_provider)
        && is_provider_id(&tab.user_provider)
        && !tab
            .identities
            .iter()
            .any(|identity| same_provider(&identity.provider_id, &tab.user_provider));
    if unlinked {
        let name = tab
            .providers
            .iter()
            .find(|provider| same_provider(&provider.id, &tab.user_provider))
            .map_or_else(
                || text.get("FoxdenUnknownProvider").to_owned(),
                |provider| provider.name.clone(),
            );
        let identity = Identity {
            provider_id: tab.user_provider.clone(),
            provider_name: name,
            subject: text.get("FoxdenNotLinkedYet").to_owned(),
        };
        rows.push(identity_row(identity, action, text));
    }
    for identity in tab.identities {
        rows.push(identity_row(identity, action, text));
    }
    let none = rows
        .is_empty()
        .then(|| view! { <p class="settings-hint">{text.get("FoxdenNoIdentities")}</p> });
    let link = (!tab.providers.is_empty()).then(|| link_form(tab.providers, action, text));
    view! {
        <p class="settings-hint">{text.get("FoxdenIdentitiesHelp")}</p>
        {none}
        {rows}
        {link}
    }
}

/// Whether two provider ids are the same GUID (dashes and case aside).
fn same_provider(one: &str, other: &str) -> bool {
    one.replace('-', "")
        .eq_ignore_ascii_case(&other.replace('-', ""))
}

/// Whether `id` is a provider's id (a GUID, any form) rather than
/// another program's provider name.
pub(crate) fn is_provider_id(id: &str) -> bool {
    let hex = id.replace('-', "");
    hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn identity_row(identity: Identity, action: &str, text: Translations) -> impl IntoView + use<> {
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            <h2>{identity.provider_name}</h2>
            <p>{text.get("FoxdenSubject")}": "<code>{identity.subject}</code></p>
            <input type="hidden" name="unlink" value=identity.provider_id/>
            <p class="settings-hint">{text.get("FoxdenUnlinkHint")}</p>
            <label class="settings-field">
                {text.get("LabelNewPassword")}
                <input class="text-field" type="password" name="new" required="" autocomplete="new-password"/>
            </label>
            <label class="settings-field">
                {text.get("LabelNewPasswordConfirm")}
                <input class="text-field" type="password" name="confirm" required="" autocomplete="new-password"/>
            </label>
            <button class="button danger" type="submit">{text.get("FoxdenUnlink")}</button>
        </form>
    }
}

fn link_form(providers: Vec<Provider>, action: &str, text: Translations) -> impl IntoView + use<> {
    let mut options = Vec::new();
    for provider in providers {
        let label = format!("{} ({})", provider.name, provider.kind.to_uppercase());
        options.push(view! { <option value=provider.id>{label}</option> });
    }
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            <h2>{text.get("FoxdenLinkIdentity")}</h2>
            <p class="settings-hint">{text.get("FoxdenLinkHint")}</p>
            <label class="settings-field">
                {text.get("FoxdenSignIn")}
                <select class="text-field" name="provider">{options}</select>
            </label>
            <label class="settings-field">
                {text.get("FoxdenDirectoryName")}
                <input class="text-field" type="text" name="username" maxlength="512" autocomplete="off"/>
            </label>
            <label class="settings-field">
                {text.get("FoxdenSubject")}
                <input class="text-field" type="text" name="subject" maxlength="512" autocomplete="off"/>
            </label>
            <button class="button" type="submit" name="link" value="true">{text.get("FoxdenLink")}</button>
        </form>
    }
}

/// Links or unlinks as `form` asks; the outcome's `?saved=` value.
pub async fn save(
    api: &ApiClient,
    caller: &Caller,
    id: &str,
    form: &PostedForm,
) -> Result<&'static str, ApiFailure> {
    let path = format!("/foxden/Users/{id}/Identities");
    if let Some(provider) = form.text("unlink") {
        if !is_provider_id(&provider) {
            return Ok("unlink-refused");
        }
        let new = form.value("new").unwrap_or_default();
        if new != form.value("confirm").unwrap_or_default() {
            return Ok("mismatch");
        }
        let body = UnlinkBody {
            new_pw: new.to_owned(),
        };
        let unlinked = api
            .delete_or_problems(caller, &format!("{path}/{provider}"), &body)
            .await;
        return match unlinked {
            Ok(Ok(())) => Ok("unlinked"),
            Ok(Err(_)) | Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => Ok("unlink-refused"),
            Err(failure) => Err(failure),
        };
    }
    let provider_id = form.text("provider").unwrap_or_default();
    if !is_provider_id(&provider_id) {
        return Ok("link-refused");
    }
    let body = LinkBody {
        provider_id,
        username: form.text("username"),
        subject: form.text("subject"),
    };
    match api.post_or_problems::<_, Value>(caller, &path, &body).await {
        Ok(Ok(_)) => Ok("linked"),
        Ok(Err(_)) => Ok("link-refused"),
        Err(ApiFailure::Status(StatusCode::CONFLICT)) => Ok("link-conflict"),
        Err(ApiFailure::Status(StatusCode::BAD_GATEWAY)) => Ok("directory-down"),
        Err(failure) => Err(failure),
    }
}
