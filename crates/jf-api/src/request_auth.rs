//! `RequestAuth`: a request's authentication, done once per request
//! (Jellyfin's `AuthService.Authenticate` + `CustomAuthenticationHandler`).

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::Utc;
use jf_auth::AuthorizationInfo;
use jf_core::PermissionKind;

use crate::ApiError;
use crate::AppState;
use crate::QueryParams;
use crate::request_credentials;

/// The looked-up credentials and whether authentication succeeded.
#[derive(Debug, Clone)]
pub struct RequestAuth {
    /// What the request said and what the lookup found (also kept when
    /// authentication failed, as Jellyfin's `AuthorizationContext` does).
    pub info: Arc<AuthorizationInfo>,
    /// False without a token, for an unknown token and for a disabled user:
    /// the request is then anonymous for every policy.
    pub succeeded: bool,
}

impl RequestAuth {
    /// The request's authentication, computed on first use and cached in the
    /// request's extensions.
    ///
    /// # Errors
    /// A database query fails.
    pub async fn of(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if let Some(auth) = parts.extensions.get::<Self>() {
            return Ok(auth.clone());
        }
        let query = QueryParams::from_query(parts.uri.query().unwrap_or_default());
        let legacy = state.config.server().enable_legacy_authorization;
        let credentials = request_credentials(&parts.headers, &query, legacy);
        let info =
            AuthorizationInfo::resolve(&state.database, credentials, &state.identity, Utc::now())
                .await
                .map_err(|error| ApiError::Internal(format!("authenticating: {error}")))?;
        let disabled = info
            .user
            .as_ref()
            .is_some_and(|user| user.has_permission(PermissionKind::IsDisabled));
        let succeeded = info.has_token() && info.is_authenticated && !disabled;
        let auth = Self {
            info: Arc::new(info),
            succeeded,
        };
        parts.extensions.insert(auth.clone());
        Ok(auth)
    }

    /// The principal policies see: the info when authentication succeeded.
    #[must_use]
    pub fn principal(&self) -> Option<&AuthorizationInfo> {
        self.succeeded.then_some(&*self.info)
    }
}

impl FromRequestParts<AppState> for RequestAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        Self::of(parts, state).await
    }
}
