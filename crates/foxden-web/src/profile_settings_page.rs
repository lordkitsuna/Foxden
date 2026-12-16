//! The user's own profile (`/web/settings/profile`), as jellyfin-web's
//! "Profile" page: their image (upload, delete; `/UserImage`), and their
//! password for users signing in with one (`POST /Users/{id}/Password`,
//! the current one first when they have one). Plain forms, no script.

use axum::extract::Multipart;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::UpdateUserPassword;
use foxden_model::generated::objects::UserDto;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::sign_in_tab;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The page's address below the web root.
const PAGE: &str = "settings/profile";

/// The largest image upload, as the image editor's.
pub const MAX_UPLOAD_BYTES: usize = 22 * 1000 * 1000;

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct ProfileQuery {
    /// The outcome of the last change ([`Outcome::as_query`]).
    done: Option<String>,
}

/// How a change ended, for the page's notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    PasswordSaved,
    PasswordMismatch,
    /// The current password was wrong.
    PasswordRefused,
    /// The image or its deletion was refused.
    ImageFailed,
}

impl Outcome {
    const ALL: [Self; 4] = [
        Self::PasswordSaved,
        Self::PasswordMismatch,
        Self::PasswordRefused,
        Self::ImageFailed,
    ];

    fn as_query(self) -> &'static str {
        match self {
            Self::PasswordSaved => "password",
            Self::PasswordMismatch => "mismatch",
            Self::PasswordRefused => "refused",
            Self::ImageFailed => "image",
        }
    }

    fn from_query(query: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_query() == query)
    }

    fn message_key(self) -> &'static str {
        match self {
            Self::PasswordSaved => "PasswordSaved",
            Self::PasswordMismatch => "PasswordMatchError",
            Self::PasswordRefused => "FoxdenWrongCurrentPassword",
            Self::ImageFailed => "ErrorDefault",
        }
    }
}

/// `GET /web/settings/profile`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<ProfileQuery>,
) -> Result<Response, PageError> {
    let (shell, user) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state.api.get::<UserDto>(&caller, "/Users/Me"),
    );
    let shell = shell?.in_section(Section::Other);
    let user = user?;
    let spoilers = shell.spoilers;
    let text = caller.translations();
    let title = text.get("Profile");
    let notice = query
        .done
        .as_deref()
        .and_then(Outcome::from_query)
        .map(|outcome| text.get(outcome.message_key()));
    let local = user
        .policy
        .as_ref()
        .is_none_or(|policy| sign_in_tab::uses_local_password(&policy.authentication_provider_id));
    let password = local.then(|| password_form(user.has_configured_password, text));
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Profile/>
                {notice.map(|message| view! { <p class="settings-hint" role="status">{message}</p> })}
                {image_section(&user, text)}
                {password}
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

/// The user's image, a form replacing it and one deleting it.
fn image_section(user: &UserDto, text: Translations) -> impl IntoView + use<> {
    let image = user.primary_image_tag.as_ref().map(|tag| {
        let src = format!("UserImage?userId={}&tag={tag}", user.id);
        view! {
            <img class="profile-image" src=src alt="" width="120" height="120"/>
            <form method="post" action=format!("web/{PAGE}/image/delete")>
                <button class="button danger" type="submit">{text.get("DeleteImage")}</button>
            </form>
        }
    });
    view! {
        <section class="settings-form">
            {image}
            <form class="settings-form" method="post" action=format!("web/{PAGE}/image") enctype="multipart/form-data">
                <input type="file" name="file" accept="image/*" required=""/>
                <button class="button" type="submit">{text.get("Upload")}</button>
            </form>
        </section>
    }
}

/// The password form: the current one (when the user has one), the new
/// one twice.
fn password_form(has_password: bool, text: Translations) -> impl IntoView + use<> {
    let current = has_password.then(|| {
        view! {
            <label class="settings-field">
                {text.get("LabelCurrentPassword")}
                <input class="text-field" type="password" name="current" autocomplete="current-password"/>
            </label>
        }
    });
    view! {
        <form class="settings-form" method="post" action=format!("web/{PAGE}/password")>
            <h2>{text.get("HeaderPassword")}</h2>
            {current}
            <label class="settings-field">
                {text.get("LabelNewPassword")}
                <input class="text-field" type="password" name="new" autocomplete="new-password"/>
            </label>
            <label class="settings-field">
                {text.get("LabelNewPasswordConfirm")}
                <input class="text-field" type="password" name="confirm" autocomplete="new-password"/>
            </label>
            <button class="button" type="submit">{text.get("SavePassword")}</button>
        </form>
    }
}

/// Back to the page, saying how the change ended (`None`: nothing to
/// say).
fn back(caller: &Caller, outcome: Option<Outcome>) -> Response {
    let page = match outcome {
        Some(outcome) => format!("{PAGE}?done={}", outcome.as_query()),
        None => PAGE.to_owned(),
    };
    Redirect::to(&caller.base().web(&page)).into_response()
}

/// The signed-in user's id.
async fn own_id(state: &WebState, caller: &Caller) -> Result<String, ApiFailure> {
    let user: UserDto = state.api.get(caller, "/Users/Me").await?;
    Ok(user.id.to_string())
}

/// What a refused change says; other failures are the page's.
fn refused(result: Result<(), ApiFailure>, outcome: Outcome) -> Result<Option<Outcome>, PageError> {
    match result {
        Ok(()) => Ok(None),
        Err(ApiFailure::Status(
            StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND,
        )) => Ok(Some(outcome)),
        Err(failure) => Err(PageError(failure)),
    }
}

/// `POST /web/settings/profile/password`.
pub async fn save_password(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let new = form.value("new").unwrap_or_default();
    if new != form.value("confirm").unwrap_or_default() {
        return Ok(back(&caller, Some(Outcome::PasswordMismatch)));
    }
    let id = own_id(&state, &caller).await?;
    let change = UpdateUserPassword {
        current_pw: form.value("current").map(str::to_owned),
        new_pw: Some(new.to_owned()),
        ..UpdateUserPassword::default()
    };
    let path = format!("/Users/{id}/Password");
    let result = state
        .api
        .post_ignoring_answer(&caller, &path, &change)
        .await;
    let outcome = refused(result, Outcome::PasswordRefused)?.unwrap_or(Outcome::PasswordSaved);
    Ok(back(&caller, Some(outcome)))
}

/// `POST /web/settings/profile/image`: the posted file as the user's
/// image.
pub async fn upload_image(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let mut file = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            let content_type = field.content_type().unwrap_or_default().to_owned();
            if let Ok(bytes) = field.bytes().await {
                file = Some((content_type, bytes));
            }
        }
    }
    let Some((content_type, bytes)) = file.filter(|(_, bytes)| !bytes.is_empty()) else {
        return Ok(back(&caller, Some(Outcome::ImageFailed)));
    };
    let encoded = {
        use base64::Engine;

        base64::engine::general_purpose::STANDARD.encode(&bytes)
    };
    let id = own_id(&state, &caller).await?;
    let path = format!("/UserImage?userId={id}");
    let result = state
        .api
        .post_text(&caller, &path, &content_type, encoded)
        .await;
    Ok(back(&caller, refused(result, Outcome::ImageFailed)?))
}

/// `POST /web/settings/profile/image/delete`.
pub async fn delete_image(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let id = own_id(&state, &caller).await?;
    let result = state
        .api
        .delete(&caller, &format!("/UserImage?userId={id}"))
        .await;
    Ok(back(&caller, refused(result, Outcome::ImageFailed)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_survive_the_query() {
        for outcome in Outcome::ALL {
            assert_eq!(
                Outcome::from_query(outcome.as_query()),
                Some(outcome),
                "{outcome:?}"
            );
        }
        assert_eq!(Outcome::from_query("other"), None);
    }
}
