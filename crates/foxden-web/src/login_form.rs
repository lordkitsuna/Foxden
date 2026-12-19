//! `login_form::render`: the sign-in page: the user name and password
//! form and, when the server allows it, the way to Quick Connect (no
//! script needed for either).

use axum::response::Response;
use leptos::prelude::*;

use crate::asset;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::provider_button::ProviderButton;
use crate::spoiler_protection::SpoilerProtection;
use crate::web_state::WebState;

/// What the page shows besides the form.
#[derive(Debug, Clone)]
pub struct LoginForm {
    /// A string key shown above the form.
    pub error_key: Option<&'static str>,
    /// Where to go afterwards (`BasePath::return_to`).
    pub next: String,
    pub quick_connect: QuickConnectOffer,
    /// A button per enabled OpenID Connect provider.
    pub providers: Vec<ProviderButton>,
}

/// A provider's sign-in button.
struct ProviderLink {
    /// "Sign in with {name}".
    label: String,
    /// The form's action.
    action: String,
}

/// A form per provider button, each posting `next` along.
fn provider_forms(buttons: &[ProviderLink], next: &str) -> impl IntoView + use<> {
    let mut forms = Vec::new();
    for button in buttons {
        let next = next.to_owned();
        forms.push(view! {
            <form method="post" action=button.action.clone() data-reload="">
                <input type="hidden" name="next" value=next/>
                <button class="button secondary" type="submit">
                    {button.label.clone()}
                </button>
            </form>
        });
    }
    forms
}

/// Whether the server lets users sign in with Quick Connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickConnectOffer {
    Offered,
    NotOffered,
}

/// The sign-in page.
pub fn render(state: &WebState, caller: &Caller, login: LoginForm) -> Response {
    let text = caller.translations();
    let error = login.error_key.map(|key| text.get(key));
    let quick_connect = (login.quick_connect == QuickConnectOffer::Offered).then(|| {
        let mut href = "web/login/quick-connect".to_owned();
        if !login.next.is_empty() {
            let encoded: String = form_urlencoded::byte_serialize(login.next.as_bytes()).collect();
            href.push_str(&format!("?next={encoded}"));
        }
        view! { <a class="button secondary" href=href>{text.get("ButtonUseQuickConnect")}</a> }
    });
    let mut buttons = Vec::new();
    for provider in &login.providers {
        buttons.push(ProviderLink {
            label: text.format("FoxdenSignInWith", &provider.name),
            action: format!("web/login/oidc/{}", provider.id),
        });
    }
    let next = login.next;
    let disclaimer = caller
        .branding()
        .and_then(|branding| branding.disclaimer())
        .map(|html| view! { <div class="login-disclaimer" inner_html=html.to_owned()></div> });
    let body = move || {
        view! {
            <div class="login-page">
                <div class="login">
                    <span class="brand">
                        <img src=asset::LOGO.href() alt=""/>
                        <span>"Foxden"</span>
                    </span>
                    <h1>{text.get("ButtonSignIn")}</h1>
                    {error.map(|message| view! { <p class="error">{message}</p> })}
                    <form method="post" action="web/login" data-reload="">
                        <input type="hidden" name="next" value=next.clone()/>
                        <label class="field">
                            {text.get("LabelUser")}
                            <input name="username" autocomplete="username" required=true/>
                        </label>
                        <label class="field">
                            {text.get("LabelPassword")}
                            <input name="password" type="password" autocomplete="current-password"/>
                        </label>
                        <button class="button" type="submit">{text.get("ButtonSignIn")}</button>
                    </form>
                    {provider_forms(&buttons, &next)}
                    {quick_connect}
                    <a class="button secondary" href="web/login/forgot-password">{text.get("ButtonForgotPassword")}</a>
                    <button class="button secondary" type="button" data-select-server hidden>{text.get("SelectServer")}</button>
                    {disclaimer}
                </div>
            </div>
        }
    };
    let page = Page {
        title: text.get("ButtonSignIn"),
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    page_shell::render(page, body)
}
