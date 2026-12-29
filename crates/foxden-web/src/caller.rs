//! `Caller`: who a page request comes from: the token and device id the
//! sign-in stored in cookies, the server's base URL, and the request's
//! extensions before routing (the client origin foxden-server resolved,
//! `ApiExtensions`), passed on to the API.

use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::Extensions;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::header;
use axum::http::request::Parts;
use uuid::Uuid;

use crate::api_extensions::ApiExtensions;
use crate::base_path::BasePath;
use crate::client_host::ClientHost;
use crate::https_request::HttpsRequest;
use crate::music_queue::MUSIC_COOKIE;
use crate::page_branding::PageBranding;
use crate::sync_play_bar::SYNC_PLAY_COOKIE;
use crate::translations::Translations;

/// The cookie holding the access token.
pub const TOKEN_COOKIE: &str = "foxden_token";
/// The cookie naming the language the browser chose (our settings page).
pub const LANGUAGE_COOKIE: &str = "foxden_language";
/// The cookie holding a pending Quick Connect secret.
pub const QUICK_CONNECT_COOKIE: &str = "foxden_quick_connect";
/// The cookie binding an OpenID Connect sign-in to this browser.
pub const OIDC_COOKIE: &str = "foxden_oidc";
/// The cookie marking the browser's OpenID Connect sign-in as a link of
/// the signed-in user's account (its callback then returns to settings).
pub const OIDC_LINK_COOKIE: &str = "foxden_oidc_link";
/// The cookie naming the theme version the browser has cached.
pub const THEME_COOKIE: &str = "foxden_theme";
/// The cookie holding the browser's device id.
pub const DEVICE_COOKIE: &str = "foxden_device";
/// The cookie marking the token as a guest's (P21.5, `1`).
pub const GUEST_COOKIE: &str = "foxden_guest";
/// How the web client names itself to the API.
const CLIENT_NAME: &str = "Foxden Web";
const DEVICE_NAME: &str = "Web Browser";

/// The browser behind a page request.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one request (cookies, the scheme)"
)]
pub struct Caller {
    base: BasePath,
    token: Option<String>,
    device_id: String,
    /// The theme version the browser says it has cached.
    cached_theme: Option<String>,
    translations: Translations,
    quick_connect_secret: Option<String>,
    oidc_binding: Option<String>,
    /// The OpenID Connect sign-in under way links the user's account.
    oidc_linking: bool,
    /// The browser keeps a music queue (`foxden-music`, ADR 0035).
    music_queue: bool,
    /// The SyncPlay group this browser is in (`foxden-syncplay`).
    sync_play_group: Option<String>,
    /// The token is a guest's, let in by a link (P21.5).
    guest: bool,
    /// The request came over HTTPS: cookies are `Secure`.
    https: bool,
    /// The host the browser reached (`ClientHost`).
    host: Option<String>,
    extensions: Extensions,
    /// The server's branding (`page_branding::attach`, page routes only).
    branding: Option<Arc<PageBranding>>,
}

impl Caller {
    /// The server's base URL.
    pub fn base(&self) -> &BasePath {
        &self.base
    }

    /// Whether the browser has the theme of version `version` cached.
    pub fn has_cached_theme(&self, version: &str) -> bool {
        self.cached_theme.as_deref() == Some(version)
    }

    /// Whether the browser keeps a music queue: every page then renders
    /// the music player.
    pub fn has_music_queue(&self) -> bool {
        self.music_queue
    }

    /// The SyncPlay group this browser is in: every page then renders the
    /// SyncPlay bar, which joins it.
    pub fn sync_play_group(&self) -> Option<&str> {
        self.sync_play_group.as_deref()
    }

    /// The same browser without its token, for the API's anonymous
    /// routes (a guest's token would be refused there).
    #[must_use]
    pub fn without_token(&self) -> Self {
        Self {
            token: None,
            ..self.clone()
        }
    }

    /// Whether the page was asked for over HTTPS.
    pub fn is_https(&self) -> bool {
        self.https
    }

    /// The host the browser reached, if foxden-server said.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// Whether the browser is a guest let in by a link (P21.5): its
    /// token reaches only its group's queue.
    pub fn is_guest(&self) -> bool {
        self.guest
    }

    /// The page's language and strings.
    pub fn translations(&self) -> Translations {
        self.translations
    }

    /// The Quick Connect secret this browser waits on, if any.
    pub fn quick_connect_secret(&self) -> Option<&str> {
        self.quick_connect_secret.as_deref()
    }

    /// The secret of the OpenID Connect sign-in this browser began.
    #[must_use]
    pub fn oidc_binding(&self) -> Option<&str> {
        self.oidc_binding.as_deref()
    }

    /// Whether the OpenID Connect sign-in this browser began links the
    /// signed-in user's account.
    #[must_use]
    pub fn is_oidc_linking(&self) -> bool {
        self.oidc_linking
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn extensions(&self) -> &Extensions {
        &self.extensions
    }

    /// The server's branding; `None` where it was not read.
    pub fn branding(&self) -> Option<&PageBranding> {
        self.branding.as_deref()
    }

    /// The `Authorization` header Jellyfin clients send.
    pub fn authorization(&self) -> String {
        let version = env!("CARGO_PKG_VERSION");
        let mut value = format!(
            "MediaBrowser Client=\"{CLIENT_NAME}\", Device=\"{DEVICE_NAME}\", DeviceId=\"{}\", Version=\"{version}\"",
            self.device_id
        );
        if let Some(token) = &self.token {
            value.push_str(&format!(", Token=\"{token}\""));
        }
        value
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let token = cookie(&parts.headers, TOKEN_COOKIE).filter(|token| is_header_safe(token));
        let device_id = cookie(&parts.headers, DEVICE_COOKIE)
            .filter(|id| is_header_safe(id))
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let base = parts
            .extensions
            .get::<BasePath>()
            .cloned()
            .unwrap_or_default();
        Ok(Self {
            base,
            token,
            device_id,
            quick_connect_secret: cookie(&parts.headers, QUICK_CONNECT_COOKIE)
                .filter(|secret| is_header_safe(secret)),
            oidc_binding: cookie(&parts.headers, OIDC_COOKIE).filter(|secret| is_base64url(secret)),
            oidc_linking: cookie(&parts.headers, OIDC_LINK_COOKIE)
                .is_some_and(|value| value == "1"),
            cached_theme: cookie(&parts.headers, THEME_COOKIE),
            music_queue: cookie(&parts.headers, MUSIC_COOKIE).as_deref() == Some("1"),
            sync_play_group: cookie(&parts.headers, SYNC_PLAY_COOKIE).filter(|id| is_group_id(id)),
            guest: cookie(&parts.headers, GUEST_COOKIE).as_deref() == Some("1"),
            https: parts.extensions.get::<HttpsRequest>().is_some(),
            host: parts
                .extensions
                .get::<ClientHost>()
                .map(|ClientHost(host)| host.clone()),
            translations: Translations::choose(
                cookie(&parts.headers, LANGUAGE_COOKIE).as_deref(),
                parts
                    .headers
                    .get(header::ACCEPT_LANGUAGE)
                    .and_then(|value| value.to_str().ok()),
            ),
            extensions: parts
                .extensions
                .get::<ApiExtensions>()
                .map(|kept| kept.0.clone())
                .unwrap_or_default(),
            branding: parts.extensions.get::<Arc<PageBranding>>().cloned(),
        })
    }
}

/// A `Set-Cookie` value for the web client's path, out of the page
/// scripts' reach (`HttpOnly`).
pub fn cookie_header(caller: &Caller, name: &str, value: &str, max_age: u32) -> HeaderValue {
    let text = format!("{}; HttpOnly", cookie_text(caller, name, value, max_age));
    HeaderValue::from_str(&text).expect("cookie values are header-safe")
}

/// `name=value` with the web client's path, `max_age` and `SameSite=Lax`,
/// `Secure` for a request over HTTPS.
pub fn cookie_text(caller: &Caller, name: &str, value: &str, max_age: u32) -> String {
    let path = caller.base.web("");
    let path = path.trim_end_matches('/');
    let mut text = format!("{name}={value}; Path={path}; Max-Age={max_age}; SameSite=Lax");
    if caller.https {
        text.push_str("; Secure");
    }
    text
}

/// A group id as the API writes it (hex digits, dashes or not).
pub fn is_group_id(id: &str) -> bool {
    (32..=36).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

/// The value of cookie `name`, if sent.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for header_value in headers.get_all(header::COOKIE) {
        let Ok(text) = header_value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == name
            {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Whether `value` is unpadded base64url text (a sign-in's binding).
fn is_base64url(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Whether `value` can go inside a quoted header parameter as is.
fn is_header_safe(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_is_base64url() {
        assert!(is_base64url("Zu_a-4avo2"));
        assert!(!is_base64url(""));
        assert!(!is_base64url("a b"));
        assert!(!is_base64url("a\"b"));
    }

    #[test]
    fn cookies_are_read_by_name() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            "a=1; foxden_token=abc123".parse().expect("valid"),
        );
        headers.append(
            header::COOKIE,
            "foxden_device=dev-1".parse().expect("valid"),
        );
        assert_eq!(cookie(&headers, TOKEN_COOKIE).as_deref(), Some("abc123"));
        assert_eq!(cookie(&headers, DEVICE_COOKIE).as_deref(), Some("dev-1"));
        assert_eq!(cookie(&headers, "missing"), None);
        assert!(!is_header_safe("a\"b"), "quotes would break the header");
    }
}
