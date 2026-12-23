//! `AuthorizationInfo`: who a request is, once its token is looked up
//! (Jellyfin's `AuthorizationContext.GetAuthorizationInfoFromDictionary`).

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::ServerIdentity;
use foxden_core::UserAccess;
use foxden_db::ApiKeyRecord;
use foxden_db::Database;
use foxden_db::DeviceRecord;
use uuid::Uuid;

use crate::RequestCredentials;

/// Column limits of `devices.device_name` and `devices.app_version`.
const DEVICE_NAME_MAX: usize = 64;
const APP_VERSION_MAX: usize = 32;
/// A device's last activity is saved when older than this.
const ACTIVITY_REFRESH: TimeDelta = TimeDelta::minutes(3);

/// The request's identity after the token lookup.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AuthorizationInfo {
    pub client: Option<String>,
    pub device: Option<String>,
    pub device_id: Option<String>,
    pub version: Option<String>,
    pub token: Option<String>,
    /// The session's user; `None` for API keys and unknown tokens.
    pub user_id: Option<Uuid>,
    /// That user's permissions and schedules (Jellyfin `User`).
    pub user: Option<UserAccess>,
    pub is_api_key: bool,
    pub is_authenticated: bool,
    /// A guest let into one SyncPlay group by a link (P21.5): it acts
    /// with `user`'s access, behind foxden-api's guest gate, and its session
    /// has no user.
    pub is_guest: bool,
}

impl AuthorizationInfo {
    /// Jellyfin `HasToken`: not null, empty or white space.
    #[must_use]
    pub fn has_token(&self) -> bool {
        has_text(self.token.as_deref())
    }

    /// Resolves `credentials`: a device session's token fills the missing
    /// client fields and updates the stored device name, app version
    /// (except for Chromecast clients) and last activity; an API key's
    /// token uses the server's identity. An unknown token stays
    /// unauthenticated.
    ///
    /// # Errors
    /// A database query fails.
    pub async fn resolve(
        database: &Database,
        credentials: RequestCredentials,
        server: &ServerIdentity,
        now: DateTime<Utc>,
    ) -> Result<Self, foxden_db::Error> {
        let mut info = Self {
            client: credentials.client,
            device: credentials.device,
            device_id: credentials.device_id,
            version: credentials.version,
            token: credentials.token,
            ..Self::default()
        };
        let Some(token) = info.token.clone().filter(|_| info.has_token()) else {
            return Ok(info);
        };
        if let Some((mut device, user)) = database.devices().session_by_access_token(&token).await?
        {
            if info.apply_device(&mut device, now) {
                database.devices().update_seen(&device).await?;
            }
            info.user = Some(user);
        } else if let Some(key) = database.api_keys().by_access_token(&token).await? {
            info.apply_api_key(&key, server);
        }
        Ok(info)
    }

    /// Merges a device session; returns whether the device changed.
    ///
    /// The device id is always the token's (Jellyfin keeps a request's
    /// own and fills only a blank one): sessions, remote control and
    /// transcode jobs are keyed by it, so another user's device id in the
    /// header would take over that user's session.
    fn apply_device(&mut self, device: &mut DeviceRecord, now: DateTime<Utc>) -> bool {
        self.is_authenticated = true;
        self.user_id = Some(device.user_id);
        let mut changed = false;
        fill(&mut self.client, &device.app_name);
        self.device_id = Some(device.device_id.clone());
        let client = self.client.as_deref().unwrap_or_default();
        let may_update = !client.to_lowercase().contains("chromecast");
        changed |= merge(
            &mut self.device,
            &mut device.device_name,
            DEVICE_NAME_MAX,
            may_update,
        );
        changed |= merge(
            &mut self.version,
            &mut device.app_version,
            APP_VERSION_MAX,
            may_update,
        );
        if now - device.date_last_activity > ACTIVITY_REFRESH {
            device.date_last_activity = now;
            changed = true;
        }
        changed
    }

    fn apply_api_key(&mut self, key: &ApiKeyRecord, server: &ServerIdentity) {
        self.is_authenticated = true;
        self.is_api_key = true;
        self.client = Some(key.name.clone());
        self.token = Some(key.access_token.clone());
        fill(&mut self.device_id, &server.id);
        fill(&mut self.device, &server.name);
        fill(&mut self.version, &server.version);
    }
}

fn has_text(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

/// Sets `field` to `stored` when the request left it blank.
fn fill(field: &mut Option<String>, stored: &str) {
    if !has_text(field.as_deref()) {
        *field = Some(stored.to_owned());
    }
}

/// A blank request value takes the stored one; a different one (ignoring
/// case) replaces the stored one when allowed, cut to the column's length.
/// Returns whether the stored value changed.
fn merge(
    field: &mut Option<String>,
    stored: &mut String,
    max_chars: usize,
    may_update: bool,
) -> bool {
    let Some(value) = field.as_deref().filter(|value| has_text(Some(value))) else {
        *field = Some(stored.clone());
        return false;
    };
    if !may_update || eq_ignore_case(value, stored) {
        return false;
    }
    let value: String = value.chars().take(max_chars).collect();
    if value == *stored {
        return false;
    }
    *stored = value;
    true
}

/// .NET `OrdinalIgnoreCase` for these short names: compare per character,
/// upper-cased.
fn eq_ignore_case(left: &str, right: &str) -> bool {
    left.chars()
        .flat_map(char::to_uppercase)
        .eq(right.chars().flat_map(char::to_uppercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(now: DateTime<Utc>) -> DeviceRecord {
        DeviceRecord {
            id: 1,
            user_id: Uuid::nil(),
            app_name: "Jellyfin Android".to_owned(),
            app_version: "2.6.0".to_owned(),
            device_name: "Pixel".to_owned(),
            device_id: "d1".to_owned(),
            is_active: true,
            date_created: now,
            date_last_activity: now,
        }
    }

    #[test]
    fn blanks_are_filled_from_the_device() {
        let now = Utc::now();
        let mut stored = device(now);
        let mut info = AuthorizationInfo {
            device: Some(" ".to_owned()),
            ..AuthorizationInfo::default()
        };
        assert!(!info.apply_device(&mut stored, now));
        assert_eq!(info.client.as_deref(), Some("Jellyfin Android"));
        assert_eq!(info.device.as_deref(), Some("Pixel"));
        assert_eq!(info.version.as_deref(), Some("2.6.0"));
        assert_eq!(info.device_id.as_deref(), Some("d1"));
        assert!(info.is_authenticated);
    }

    #[test]
    fn the_device_id_is_the_tokens() {
        let now = Utc::now();
        let mut stored = device(now);
        let mut info = AuthorizationInfo {
            device_id: Some("someone-elses".to_owned()),
            ..AuthorizationInfo::default()
        };
        info.apply_device(&mut stored, now);
        assert_eq!(info.device_id.as_deref(), Some("d1"));
    }

    #[test]
    fn new_names_and_versions_are_saved_except_for_chromecast() {
        let now = Utc::now();
        let mut stored = device(now);
        let mut info = AuthorizationInfo {
            device: Some("PIXEL".to_owned()),
            version: Some("2.7.0".to_owned()),
            ..AuthorizationInfo::default()
        };
        assert!(info.apply_device(&mut stored, now), "the version changed");
        assert_eq!(stored.device_name, "Pixel", "same name ignoring case");
        assert_eq!(stored.app_version, "2.7.0");

        let mut stored = device(now);
        let mut cast = AuthorizationInfo {
            client: Some("Chromecast".to_owned()),
            version: Some("9".to_owned()),
            ..AuthorizationInfo::default()
        };
        assert!(!cast.apply_device(&mut stored, now));
        assert_eq!(stored.app_version, "2.6.0");
    }

    #[test]
    fn activity_is_saved_after_three_minutes() {
        let now = Utc::now();
        let mut stored = device(now - TimeDelta::minutes(4));
        let mut info = AuthorizationInfo::default();
        assert!(info.apply_device(&mut stored, now));
        assert_eq!(stored.date_last_activity, now);
    }

    #[test]
    fn long_names_are_cut_to_the_column() {
        let now = Utc::now();
        let mut stored = device(now);
        let mut info = AuthorizationInfo {
            device: Some("x".repeat(100)),
            ..AuthorizationInfo::default()
        };
        assert!(info.apply_device(&mut stored, now));
        assert_eq!(stored.device_name.chars().count(), DEVICE_NAME_MAX);
        assert_eq!(
            info.device.as_deref().map(str::len),
            Some(100),
            "the request keeps its value"
        );
    }
}
