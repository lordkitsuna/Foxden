use chrono::NaiveDate;
use foxden_core::DynamicDayOfWeek;
use foxden_core::UserAccess;
use uuid::Uuid;

use super::*;

fn user(permissions: &[PermissionKind]) -> AuthorizationInfo {
    AuthorizationInfo {
        is_authenticated: true,
        user_id: Some(Uuid::nil()),
        user: Some(UserAccess {
            id: Uuid::nil(),
            username: "erin".to_owned(),
            permissions: permissions.to_vec(),
            access_schedules: Vec::new(),
        }),
        ..AuthorizationInfo::default()
    }
}

fn api_key() -> AuthorizationInfo {
    AuthorizationInfo {
        is_authenticated: true,
        is_api_key: true,
        ..AuthorizationInfo::default()
    }
}

fn noon() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 11, 19)
        .and_then(|day| day.and_hms_opt(12, 0, 0))
        .unwrap()
}

fn context(principal: Option<&AuthorizationInfo>) -> PolicyContext<'_> {
    PolicyContext {
        principal,
        is_local: true,
        wizard_completed: true,
        cross_origin: false,
        local_now: noon(),
    }
}

const REMOTE: PermissionKind = PermissionKind::EnableRemoteAccess;
const ADMIN: PermissionKind = PermissionKind::IsAdministrator;

#[test]
fn default_needs_a_principal() {
    assert!(!Policy::Default.allows(&context(None)));
    let plain = user(&[REMOTE]);
    assert!(Policy::Default.allows(&context(Some(&plain))));
    assert!(Policy::Default.allows(&context(Some(&api_key()))));
}

#[test]
fn remote_access_is_checked_off_the_lan() {
    let local_only = user(&[]);
    assert!(Policy::Default.allows(&context(Some(&local_only))));
    let remote = PolicyContext {
        is_local: false,
        ..context(Some(&local_only))
    };
    assert!(!Policy::Default.allows(&remote));
    let admin_local_only = user(&[ADMIN]);
    let remote_admin = PolicyContext {
        is_local: false,
        ..context(Some(&admin_local_only))
    };
    assert!(!Policy::Default.allows(&remote_admin), "admins too");
}

#[test]
fn schedules_apply_unless_ignored_or_admin() {
    let mut night_only = user(&[REMOTE]);
    if let Some(access) = night_only.user.as_mut() {
        access.access_schedules.push(AccessSchedule {
            day_of_week: DynamicDayOfWeek::Everyday,
            start_hour: 20.0,
            end_hour: 22.0,
        });
    }
    assert!(!Policy::Default.allows(&context(Some(&night_only))));
    assert!(Policy::IgnoreParentalControl.allows(&context(Some(&night_only))));
    if let Some(access) = night_only.user.as_mut() {
        access.permissions.push(ADMIN);
    }
    assert!(Policy::Default.allows(&context(Some(&night_only))));
}

#[test]
fn first_time_setup() {
    let wizard = PolicyContext {
        wizard_completed: false,
        ..context(None)
    };
    assert!(Policy::FirstTimeSetupOrElevated.allows(&wizard));
    assert!(Policy::FirstTimeSetupOrDefault.allows(&wizard));
    assert!(!Policy::FirstTimeSetupOrElevated.allows(&context(None)));
    assert!(!Policy::FirstTimeSetupOrDefault.allows(&context(None)));
    let plain = user(&[REMOTE]);
    assert!(Policy::FirstTimeSetupOrDefault.allows(&context(Some(&plain))));
    assert!(!Policy::FirstTimeSetupOrElevated.allows(&context(Some(&plain))));
    let admin = user(&[ADMIN, REMOTE]);
    assert!(Policy::FirstTimeSetupOrElevated.allows(&context(Some(&admin))));
}

#[test]
fn other_sites_cannot_drive_the_open_wizard() {
    let from_elsewhere = PolicyContext {
        wizard_completed: false,
        cross_origin: true,
        ..context(None)
    };
    assert!(!Policy::FirstTimeSetupOrElevated.allows(&from_elsewhere));
    assert!(!Policy::FirstTimeSetupOrDefault.allows(&from_elsewhere));
    let admin = user(&[ADMIN, REMOTE]);
    let signed_in = PolicyContext {
        principal: Some(&admin),
        ..from_elsewhere
    };
    assert!(
        Policy::FirstTimeSetupOrElevated.allows(&signed_in),
        "a token is not sent by other sites"
    );
}

#[test]
fn elevation() {
    let plain = user(&[REMOTE]);
    assert!(!Policy::RequiresElevation.allows(&context(Some(&plain))));
    assert!(Policy::RequiresElevation.allows(&context(Some(&api_key()))));
}

#[test]
fn elevation_checks_remote_access_off_the_lan() {
    let local_admin = user(&[ADMIN]);
    assert!(Policy::RequiresElevation.allows(&context(Some(&local_admin))));
    let remote = PolicyContext {
        is_local: false,
        ..context(Some(&local_admin))
    };
    assert!(
        !Policy::RequiresElevation.allows(&remote),
        "an administrator without remote access, from outside"
    );
    let remote_admin = user(&[ADMIN, REMOTE]);
    let allowed = PolicyContext {
        is_local: false,
        ..context(Some(&remote_admin))
    };
    assert!(Policy::RequiresElevation.allows(&allowed));
    let key = api_key();
    let remote_key = PolicyContext {
        is_local: false,
        ..context(Some(&key))
    };
    assert!(Policy::RequiresElevation.allows(&remote_key), "API keys");
}

#[test]
fn permissions() {
    let downloader = user(&[PermissionKind::EnableContentDownloading]);
    let download = Policy::Permission(PermissionKind::EnableContentDownloading);
    assert!(download.allows(&context(Some(&downloader))));
    assert!(!download.allows(&context(Some(&user(&[])))));
    assert!(download.allows(&context(Some(&api_key()))));
    assert!(!download.allows(&context(None)));
}

#[test]
fn permissions_check_remote_access_and_schedules() {
    let download = Policy::Permission(PermissionKind::EnableContentDownloading);
    let local_only = user(&[PermissionKind::EnableContentDownloading]);
    let remote = PolicyContext {
        is_local: false,
        ..context(Some(&local_only))
    };
    assert!(
        !download.allows(&remote),
        "a remote user without remote access"
    );
    let mut night_only = user(&[REMOTE, PermissionKind::EnableContentDownloading]);
    if let Some(access) = night_only.user.as_mut() {
        access.access_schedules.push(AccessSchedule {
            day_of_week: DynamicDayOfWeek::Everyday,
            start_hour: 20.0,
            end_hour: 22.0,
        });
    }
    assert!(
        !download.allows(&context(Some(&night_only))),
        "outside the access schedule"
    );
    let admin = user(&[ADMIN, REMOTE]);
    assert!(
        !download.allows(&context(Some(&admin))),
        "administrators need the permission too (stricter than Jellyfin)"
    );
}
