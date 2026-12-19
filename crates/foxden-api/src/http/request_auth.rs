//! `RequestAuth`: a request's authentication, done once per request
//! (Jellyfin's `AuthService.Authenticate` + `CustomAuthenticationHandler`).

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_auth::RequestCredentials;
use foxden_core::PermissionKind;
use foxden_sync_play::GuestPass;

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
    /// The pass of a guest token (P21.5).
    pub guest: Option<Arc<GuestPass>>,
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
        let now = Utc::now();
        let guest = credentials.token.as_deref().and_then(|token| {
            state
                .sync_play
                .read(|groups| groups.guest(token, now).cloned())
        });
        let info = match &guest {
            Some(pass) => guest_info(state, credentials, pass).await?,
            None => AuthorizationInfo::resolve(&state.database, credentials, &state.identity, now)
                .await
                .map_err(|error| ApiError::Internal(format!("authenticating: {error}")))?,
        };
        let disabled = info
            .user
            .as_ref()
            .is_some_and(|user| user.has_permission(PermissionKind::IsDisabled));
        let succeeded = info.has_token() && info.is_authenticated && !disabled;
        let auth = Self {
            info: Arc::new(info),
            succeeded,
            guest: guest.map(Arc::new),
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

/// A guest's identity: its own device (named after the guest) on the web
/// client, acting with the link creator's access but never as an
/// administrator (who may act for other users, as `UserId` asks).
async fn guest_info(
    state: &AppState,
    credentials: RequestCredentials,
    pass: &GuestPass,
) -> Result<AuthorizationInfo, ApiError> {
    let mut user = state.database.users().access(pass.creator_id).await?;
    if let Some(user) = &mut user {
        user.permissions
            .retain(|kind| *kind != PermissionKind::IsAdministrator);
    }
    Ok(AuthorizationInfo {
        client: Some(GUEST_CLIENT.to_owned()),
        device: Some(pass.name.clone()),
        device_id: Some(pass.device_id.clone()),
        version: Some(state.identity.version.clone()),
        token: credentials.token,
        user_id: Some(pass.creator_id),
        is_authenticated: user.is_some(),
        user,
        is_api_key: false,
        is_guest: true,
    })
}

/// The client name of guests' sessions.
const GUEST_CLIENT: &str = "Foxden Web (guest)";

impl FromRequestParts<AppState> for RequestAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        Self::of(parts, state).await
    }
}
