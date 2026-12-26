//! `Policy`: Jellyfin's authorization policies
//! (`ApiServiceCollectionExtensions.AddJellyfinApiAuthorization` and the
//! handlers in `Jellyfin.Api/Auth`), evaluated without I/O.

use chrono::NaiveDateTime;
use foxden_auth::AuthorizationInfo;
use foxden_core::AccessSchedule;
use foxden_core::PermissionKind;

/// An `[Authorize]` policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// `[Authorize]`: `DefaultAuthorizationRequirement` with the parental
    /// schedule.
    Default,
    /// `IgnoreParentalControl`: the default without the schedule.
    IgnoreParentalControl,
    /// `FirstTimeSetupOrDefault` and `FirstTimeSetupOrIgnoreParentalControl`
    /// (the same requirement): open during the wizard, else any user.
    FirstTimeSetupOrDefault,
    /// `FirstTimeSetupOrElevated`: open during the wizard, else admins.
    FirstTimeSetupOrElevated,
    /// `RequiresElevation`: the Administrator role claim.
    RequiresElevation,
    // Jellyfin's `LocalAccessOrRequiresElevation` and
    // `AnonymousLanAccessPolicy` are left out: the one route with either
    // (`/System/Restart`) needs an administrator here.
    /// `UserPermissionRequirement` (`CollectionManagement`, `Download`,
    /// `LiveTvAccess`, `LiveTvManagement`, `SubtitleManagement`,
    /// `LyricManagement`).
    Permission(PermissionKind),
}

/// What a policy decision depends on.
#[derive(Debug, Clone, Copy)]
pub struct PolicyContext<'a> {
    /// The authenticated principal; `None` when authentication did not
    /// succeed (no token, unknown token, disabled user).
    pub principal: Option<&'a AuthorizationInfo>,
    /// `IsInLocalNetwork` of the client address.
    pub is_local: bool,
    pub wizard_completed: bool,
    /// A browser said the request came from another origin
    /// (`BrowserSite::OtherOrigin`).
    pub cross_origin: bool,
    /// The server's local time, for access schedules.
    pub local_now: NaiveDateTime,
}

/// One handler's verdict on a requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Succeed,
    Fail,
    /// The handler did not decide.
    Pass,
}

impl Policy {
    /// Whether the policy allows the request: its requirement must be
    /// succeeded by some handler and failed by none.
    #[must_use]
    pub fn allows(self, context: &PolicyContext<'_>) -> bool {
        let verdicts = match self {
            Self::Default => [default_handler(context, true, true), Verdict::Pass],
            Self::IgnoreParentalControl => [default_handler(context, false, true), Verdict::Pass],
            Self::FirstTimeSetupOrDefault => [
                default_handler(context, false, false),
                first_time_setup(context, false),
            ],
            Self::FirstTimeSetupOrElevated => [
                default_handler(context, false, false),
                first_time_setup(context, true),
            ],
            // Unlike Jellyfin, the default handler's remote-access refusal
            // holds here too: an administrator without `EnableRemoteAccess`
            // has no administration from outside the LAN (audit,
            // 2026-12-25).
            Self::RequiresElevation => [
                succeed_if(is_admin(context)),
                only_refusal(default_handler(context, false, false)),
            ],
            // Jellyfin's default handler also runs here (remote access,
            // schedules), but only its refusals count: unlike Jellyfin, an
            // administrator needs the permission too (stricter, same API).
            Self::Permission(kind) => [
                only_refusal(default_handler(context, true, false)),
                user_permission(context, kind),
            ],
        };
        !verdicts.contains(&Verdict::Fail) && verdicts.contains(&Verdict::Succeed)
    }
}

/// `CustomAuthenticationHandler`'s role: Administrator for API keys and
/// administrators.
fn is_admin(context: &PolicyContext<'_>) -> bool {
    context.principal.is_some_and(|info| {
        info.is_api_key
            || info
                .user
                .as_ref()
                .is_some_and(|user| user.has_permission(PermissionKind::IsAdministrator))
    })
}

const fn succeed_if(condition: bool) -> Verdict {
    if condition {
        Verdict::Succeed
    } else {
        Verdict::Pass
    }
}

/// `DefaultAuthorizationHandler`. `exact` is false for subclassed
/// requirements, which it never succeeds for non-admin users.
fn default_handler(context: &PolicyContext<'_>, validate_schedule: bool, exact: bool) -> Verdict {
    let Some(info) = context.principal else {
        return Verdict::Pass;
    };
    if info.is_api_key {
        return Verdict::Succeed;
    }
    let Some(user) = info.user.as_ref() else {
        return Verdict::Pass;
    };
    if !context.is_local && !user.has_permission(PermissionKind::EnableRemoteAccess) {
        return Verdict::Fail;
    }
    if is_admin(context) {
        return Verdict::Succeed;
    }
    if validate_schedule && !AccessSchedule::any_allows(&user.access_schedules, context.local_now) {
        return Verdict::Fail;
    }
    succeed_if(exact)
}

/// A handler's refusal, its other verdicts ignored.
fn only_refusal(verdict: Verdict) -> Verdict {
    if verdict == Verdict::Fail {
        Verdict::Fail
    } else {
        Verdict::Pass
    }
}

/// `FirstTimeSetupHandler`. Unlike Jellyfin, the open wizard is not
/// open to anonymous requests a browser sent from another origin: CORS
/// lets any site read the answers, so any page the installer visits
/// could set up the server (audit, 2026-12-25).
fn first_time_setup(context: &PolicyContext<'_>, require_admin: bool) -> Verdict {
    let open_wizard =
        !context.wizard_completed && (context.principal.is_some() || !context.cross_origin);
    if open_wizard || is_admin(context) {
        Verdict::Succeed
    } else if require_admin {
        Verdict::Fail
    } else {
        // Role User: any authenticated principal that is not an admin.
        succeed_if(context.principal.is_some())
    }
}

/// `UserPermissionHandler`.
fn user_permission(context: &PolicyContext<'_>, kind: PermissionKind) -> Verdict {
    let Some(info) = context.principal else {
        return Verdict::Pass;
    };
    if info.is_api_key {
        return Verdict::Succeed;
    }
    succeed_if(
        info.user
            .as_ref()
            .is_some_and(|user| user.has_permission(kind)),
    )
}

#[cfg(test)]
mod tests;
