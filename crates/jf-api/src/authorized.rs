//! `Authorized<P>`: an extractor that admits a request only when policy `P`
//! allows it, answering 401 (not authenticated) or 403 (authenticated) with
//! an empty body otherwise, as ASP.NET's challenge and forbid do.

use std::marker::PhantomData;

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use chrono::Local;
use jf_core::LocalNetwork;
use jf_core::PermissionKind;

use crate::ApiError;
use crate::AppState;
use crate::ClientOrigin;
use crate::Policy;
use crate::PolicyContext;
use crate::RequestAuth;

/// A named policy, used as `Authorized<Policy>`.
pub trait PolicyMarker {
    const POLICY: Policy;
}

macro_rules! policies {
    ($( $(#[$meta:meta])* $name:ident => $policy:expr; )+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy)]
            pub struct $name;

            impl PolicyMarker for $name {
                const POLICY: Policy = $policy;
            }
        )+
    };
}

policies! {
    /// `[Authorize]`.
    DefaultPolicy => Policy::Default;
    IgnoreParentalControl => Policy::IgnoreParentalControl;
    /// Also `FirstTimeSetupOrIgnoreParentalControl` (same requirement).
    FirstTimeSetupOrDefault => Policy::FirstTimeSetupOrDefault;
    FirstTimeSetupOrElevated => Policy::FirstTimeSetupOrElevated;
    RequiresElevation => Policy::RequiresElevation;
    LocalAccessOrRequiresElevation => Policy::LocalAccessOrRequiresElevation;
    AnonymousLanAccess => Policy::AnonymousLanAccess;
    CollectionManagement => Policy::Permission(PermissionKind::EnableCollectionManagement);
    Download => Policy::Permission(PermissionKind::EnableContentDownloading);
    LiveTvAccess => Policy::Permission(PermissionKind::EnableLiveTvAccess);
    LiveTvManagement => Policy::Permission(PermissionKind::EnableLiveTvManagement);
    SubtitleManagement => Policy::Permission(PermissionKind::EnableSubtitleManagement);
    LyricManagement => Policy::Permission(PermissionKind::EnableLyricManagement);
}

/// A request admitted by policy `P`.
#[derive(Debug, Clone)]
pub struct Authorized<P> {
    pub auth: RequestAuth,
    policy: PhantomData<P>,
}

impl<P: PolicyMarker + Send> FromRequestParts<AppState> for Authorized<P> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let auth = RequestAuth::of(parts, state).await?;
        let origin = parts
            .extensions
            .get::<ClientOrigin>()
            .cloned()
            .unwrap_or_else(ClientOrigin::unknown);
        let network = state.config.network();
        let lan = LocalNetwork::from_settings(
            &network.local_network_subnets,
            network.enable_i_pv4,
            network.enable_i_pv6,
        );
        let context = PolicyContext {
            principal: auth.principal(),
            is_local: lan.contains(origin.remote_ip),
            wizard_completed: state.config.server().is_startup_wizard_completed,
            local_now: Local::now().naive_local(),
        };
        if P::POLICY.allows(&context) {
            return Ok(Self {
                auth,
                policy: PhantomData,
            });
        }
        let status = if auth.succeeded {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        };
        Err(ApiError::Bare(status))
    }
}
