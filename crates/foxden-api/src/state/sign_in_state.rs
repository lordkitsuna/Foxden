//! `SignInState`: the part of [`AppState`](crate::AppState) for signing
//! in other than by password alone.

use std::sync::Arc;

use foxden_auth::LoginThrottle;
use foxden_auth::OidcClient;

use crate::QuickConnect;
use crate::WrongPins;

/// Sign-ins under way and failed ones.
#[derive(Debug, Clone)]
pub struct SignInState {
    /// Pending and authorized QuickConnect requests.
    pub quick_connect: Arc<QuickConnect>,
    /// Failed logins per client address.
    pub login_throttle: Arc<LoginThrottle>,
    /// OpenID Connect sign-ins under way, provider documents.
    pub oidc: Arc<OidcClient>,
    /// Wrong password-reset PINs tried lately, from anyone.
    pub wrong_pins: Arc<WrongPins>,
}

impl SignInState {
    /// No sign-ins under way.
    ///
    /// # Panics
    /// The OIDC HTTP client cannot be built (TLS set-up is broken).
    #[must_use]
    pub fn new() -> Self {
        Self {
            quick_connect: Arc::new(QuickConnect::new()),
            login_throttle: Arc::new(LoginThrottle::new()),
            oidc: Arc::new(OidcClient::new().expect("the HTTP client builds")),
            wrong_pins: Arc::new(WrongPins::new()),
        }
    }
}

impl Default for SignInState {
    fn default() -> Self {
        Self::new()
    }
}
