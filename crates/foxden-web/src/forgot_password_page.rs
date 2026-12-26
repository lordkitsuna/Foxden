//! "Forgot password" (`/web/login/forgot-password`), as jellyfin-web's
//! pages of that name: the user name goes to `POST /Users/ForgotPassword`,
//! whose answer the page shows (ask an administrator, try again at home,
//! or a PIN file was written on the server); the PIN then goes to
//! `POST /Users/ForgotPassword/Pin` (`/web/login/forgot-password/pin`),
//! which resets the passwords of the users it names to the PIN. Plain
//! forms on pages where jellyfin-web shows alerts.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use foxden_model::generated::enums::ForgotPasswordAction;
use foxden_model::generated::objects::ForgotPasswordDto;
use foxden_model::generated::objects::ForgotPasswordPinDto;
use foxden_model::generated::objects::ForgotPasswordResult;
use foxden_model::generated::objects::PinRedeemResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::asset;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;
use crate::web_state::WebState;

/// The sign-in card with `heading` and what `content` builds.
fn card<V: IntoView + 'static>(
    state: &WebState,
    caller: &Caller,
    heading: &'static str,
    content: impl FnOnce(Translations) -> V,
) -> Response {
    let text = caller.translations();
    let body = move || {
        view! {
            <div class="login-page">
                <div class="login">
                    <span class="brand">
                        <img src=asset::LOGO.href() alt=""/>
                        <span>"Foxden"</span>
                    </span>
                    <h1>{heading}</h1>
                    {content(text)}
                </div>
            </div>
        }
    };
    let page = Page {
        title: heading,
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    page_shell::render(page, body)
}

/// `GET /web/login/forgot-password`: the user name.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Response {
    let heading = caller.translations().get("ButtonForgotPassword");
    card(&state, &caller, heading, |text| {
        view! {
            <form method="post" action="web/login/forgot-password" data-reload="">
                <label class="field">
                    {text.get("LabelUser")}
                    <input name="username" autocomplete="username" required=true/>
                </label>
                <p class="hint">{text.get("LabelForgotPasswordUsernameHelp")}</p>
                <button class="button" type="submit">{text.get("ButtonSubmit")}</button>
            </form>
            <a class="button secondary" href="web/login">{text.get("ButtonCancel")}</a>
        }
    })
}

/// `POST /web/login/forgot-password`: what the server says to do next.
pub async fn submit(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(&body);
    let request = ForgotPasswordDto {
        entered_username: form.value("username").unwrap_or_default().to_owned(),
    };
    let caller = caller.without_token();
    let asked: Result<ForgotPasswordResult, ApiFailure> = state
        .api
        .post(&caller, "/Users/ForgotPassword", &request)
        .await;
    let heading = caller.translations().get("ButtonForgotPassword");
    let result = match asked {
        Ok(result) => result,
        // Too many requests from here: say so instead of an error page.
        Err(ApiFailure::Status(StatusCode::TOO_MANY_REQUESTS)) => {
            return Ok(card(&state, &caller, heading, |text| {
                view! {
                    <p class="error">{text.get("FoxdenTooManyAttempts")}</p>
                    <a class="button secondary" href="web/login">{text.get("ButtonSignIn")}</a>
                }
            }));
        }
        Err(failure) => return Err(PageError(failure)),
    };
    Ok(card(&state, &caller, heading, move |text| {
        let message = match result.action {
            ForgotPasswordAction::ContactAdmin => text.get("MessageContactAdminToResetPassword"),
            ForgotPasswordAction::InNetworkRequired => {
                text.get("MessageForgotPasswordInNetworkRequired")
            }
            ForgotPasswordAction::PinCode => text.get("MessageForgotPasswordFileCreated"),
        };
        let pin = (result.action == ForgotPasswordAction::PinCode).then(|| {
            view! {
                <p class="hint"><code>{result.pin_file.unwrap_or_default()}</code></p>
                <p>{text.get("MessageForgotPasswordPinReset")}</p>
                <a class="button" href="web/login/forgot-password/pin">{text.get("LabelPasswordRecoveryPinCode")}</a>
            }
        });
        view! {
            <p>{message}</p>
            {pin}
            <a class="button secondary" href="web/login">{text.get("ButtonSignIn")}</a>
        }
    }))
}

/// `GET /web/login/forgot-password/pin`: the PIN.
pub async fn show_pin(State(state): State<WebState>, caller: Caller) -> Response {
    pin_form(&state, &caller, false)
}

/// The PIN form, saying the last PIN was wrong when `failed`.
fn pin_form(state: &WebState, caller: &Caller, failed: bool) -> Response {
    let heading = caller.translations().get("HeaderPasswordReset");
    card(state, caller, heading, move |text| {
        let error = failed
            .then(|| view! { <p class="error">{text.get("MessageInvalidForgotPasswordPin")}</p> });
        view! {
            {error}
            <form method="post" action="web/login/forgot-password/pin" data-reload="">
                <label class="field">
                    {text.get("LabelPasswordRecoveryPinCode")}
                    <input name="pin" autocomplete="off" required=true/>
                </label>
                <button class="button" type="submit">{text.get("ButtonSubmit")}</button>
            </form>
            <a class="button secondary" href="web/login">{text.get("ButtonCancel")}</a>
        }
    })
}

/// `POST /web/login/forgot-password/pin`: the users whose passwords the
/// PIN reset, or the form again.
pub async fn submit_pin(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(&body);
    let request = ForgotPasswordPinDto {
        pin: form.value("pin").unwrap_or_default().to_owned(),
    };
    let caller = caller.without_token();
    let redeemed: Result<PinRedeemResult, ApiFailure> = state
        .api
        .post(&caller, "/Users/ForgotPassword/Pin", &request)
        .await;
    let users = match redeemed {
        Ok(result) if result.success => result.users_reset,
        // A wrong PIN is a 404; too many count as failed sign-ins.
        Ok(_) | Err(ApiFailure::Status(_) | ApiFailure::Unauthorized) => {
            return Ok(pin_form(&state, &caller, true));
        }
        Err(failure) => return Err(PageError(failure)),
    };
    let heading = caller.translations().get("HeaderPasswordReset");
    Ok(card(&state, &caller, heading, move |text| {
        let names = users
            .into_iter()
            .map(|name| view! { <li>{name}</li> })
            .collect_view();
        view! {
            <p>{text.get("MessagePasswordResetForUsers")}</p>
            <ul>{names}</ul>
            <a class="button" href="web/login">{text.get("ButtonSignIn")}</a>
        }
    }))
}
