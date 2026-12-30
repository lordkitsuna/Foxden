//! The activity log entries Jellyfin's event consumers write
//! (`Jellyfin.Server.Implementations.Events.Consumers`): names from
//! localized phrases in the server's `UICulture`, Jellyfin's types,
//! overviews and severities.

use chrono::TimeDelta;
use foxden_db::NewActivity;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

/// `string.Format(GetLocalizedString(phrase), values)`: each `{n}` of the
/// phrase becomes the nth value, in one pass (a value holding `{1}`, as
/// an item or device name may, stays as it is).
fn phrase(culture: &str, name: &str, values: &[&str]) -> String {
    let template = foxden_core::localization::localized_string(name, culture);
    let mut text = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let placeholder = after.find('}').and_then(|close| {
            let index: usize = after[..close].parse().ok()?;
            Some((close, *values.get(index)?))
        });
        match placeholder {
            Some((close, value)) => {
                text.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                text.push('{');
                rest = after;
            }
        }
    }
    text.push_str(rest);
    text
}

/// An entry with Jellyfin's defaults (no overviews or item,
/// `Information`).
fn entry(name: String, kind: &str, user_id: Uuid) -> NewActivity {
    NewActivity {
        name,
        overview: None,
        short_overview: None,
        kind: kind.to_owned(),
        user_id,
        item_id: None,
        severity: "Information".to_owned(),
    }
}

/// `LabelIpAddressValue` of an address (empty when unknown).
fn ip_address(culture: &str, remote: Option<&str>) -> String {
    phrase(
        culture,
        "LabelIpAddressValue",
        &[remote.unwrap_or_default()],
    )
}

/// `SessionStartedLogger` / `SessionEndedLogger`: sessions with a user.
#[must_use]
pub fn session_changed(
    culture: &str,
    session: &SessionInfoDto,
    started: bool,
) -> Option<NewActivity> {
    let user_name = session
        .user_name
        .as_deref()
        .filter(|name| !name.is_empty())?;
    let device = session.device_name.as_deref().unwrap_or_default();
    let (phrase_name, kind) = if started {
        ("UserOnlineFromDevice", "SessionStarted")
    } else {
        ("UserOfflineFromDevice", "SessionEnded")
    };
    let mut activity = entry(
        phrase(culture, phrase_name, &[user_name, device]),
        kind,
        session.user_id.into_uuid(),
    );
    activity.short_overview = Some(ip_address(culture, session.remote_end_point.as_deref()));
    Some(activity)
}

/// `AuthenticationSucceededLogger`.
#[must_use]
pub fn login_succeeded(
    culture: &str,
    user_id: Uuid,
    user_name: &str,
    remote: Option<&str>,
) -> NewActivity {
    let mut activity = entry(
        phrase(culture, "AuthenticationSucceededWithUserName", &[user_name]),
        "AuthenticationSucceeded",
        user_id,
    );
    activity.short_overview = Some(ip_address(culture, remote));
    activity
}

/// `AuthenticationFailedLogger`: the name tried, no user, `Error`.
#[must_use]
pub fn login_failed(culture: &str, user_name: &str, remote: Option<&str>) -> NewActivity {
    let mut activity = entry(
        phrase(culture, "FailedLoginAttemptWithUserName", &[user_name]),
        "AuthenticationFailed",
        Uuid::nil(),
    );
    activity.severity = "Error".to_owned();
    activity.short_overview = Some(ip_address(culture, remote));
    activity
}

/// `UserLockedOutLogger`, `Error`.
#[must_use]
pub fn locked_out(culture: &str, user_id: Uuid, user_name: &str) -> NewActivity {
    let mut activity = entry(
        phrase(culture, "UserLockedOutWithName", &[user_name]),
        "UserLockedOut",
        user_id,
    );
    activity.severity = "Error".to_owned();
    activity
}

/// A user downloading an item's file.
#[derive(Debug, Clone, Copy)]
pub struct ContentDownload<'a> {
    pub user_id: Uuid,
    pub user_name: &'a str,
    pub item_id: Uuid,
    pub item_name: &'a str,
    /// The caller's client and device names, from its authorization.
    pub client: Option<&'a str>,
    pub device: Option<&'a str>,
}

/// `LibraryController.LogDownloadAsync`: who downloads what, with the
/// app and device.
#[must_use]
pub fn content_download(culture: &str, download: ContentDownload<'_>) -> NewActivity {
    let mut activity = entry(
        phrase(
            culture,
            "UserDownloadingItemWithValues",
            &[download.user_name, download.item_name],
        ),
        "UserDownloadingContent",
        download.user_id,
    );
    activity.short_overview = Some(phrase(
        culture,
        "AppDeviceValues",
        &[
            download.client.unwrap_or_default(),
            download.device.unwrap_or_default(),
        ],
    ));
    activity.item_id = Some(download.item_id.simple().to_string());
    activity
}

/// What a user change is (`UserCreatedLogger`, `UserDeletedLogger`,
/// `UserPasswordChangedLogger`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserChange {
    Created,
    /// The entry has no user, as in Jellyfin.
    Deleted,
    PasswordChanged,
}

/// The entry for a user change.
#[must_use]
pub fn user_changed(
    culture: &str,
    change: UserChange,
    user_id: Uuid,
    user_name: &str,
) -> NewActivity {
    let (phrase_name, kind, user) = match change {
        UserChange::Created => ("UserCreatedWithName", "UserCreated", user_id),
        UserChange::Deleted => ("UserDeletedWithName", "UserDeleted", Uuid::nil()),
        UserChange::PasswordChanged => (
            "UserPasswordChangedWithName",
            "UserPasswordChanged",
            user_id,
        ),
    };
    entry(phrase(culture, phrase_name, &[user_name]), kind, user)
}

/// A playback event for the activity log.
#[derive(Debug, Clone, Copy)]
pub struct Playback<'a> {
    pub user_id: Uuid,
    pub user_name: &'a str,
    pub device_name: &'a str,
    /// The DTO the session shows (`MediaInfo`).
    pub media: &'a BaseItemDto,
    /// The library item's id (`N`), if found.
    pub item_id: Option<&'a str>,
}

/// `PlaybackStartLogger` (`started`) / `PlaybackStopLogger`: stops are
/// logged only for audio and video.
#[must_use]
pub fn playback(culture: &str, playback: Playback<'_>, started: bool) -> Option<NewActivity> {
    let media_type = playback.media.media_type;
    let kind = match (started, media_type) {
        (true, MediaType::Audio) => "AudioPlayback",
        (true, MediaType::Video) => "VideoPlayback",
        (true, _) => "Playback",
        (false, MediaType::Audio) => "AudioPlaybackStopped",
        (false, MediaType::Video) => "VideoPlaybackStopped",
        (false, _) => return None,
    };
    let phrase_name = if started {
        "UserStartedPlayingItemWithValues"
    } else {
        "UserStoppedPlayingItemWithValues"
    };
    let name = item_name(playback.media);
    let mut activity = entry(
        phrase(
            culture,
            phrase_name,
            &[playback.user_name, &name, playback.device_name],
        ),
        kind,
        playback.user_id,
    );
    activity.item_id = playback.item_id.map(str::to_owned);
    Some(activity)
}

/// `GetItemName`: "Series - Name", "Artist - Name" or both.
fn item_name(item: &BaseItemDto) -> String {
    let mut name = item.name.clone().unwrap_or_default();
    if let Some(series) = item
        .series_name
        .as_deref()
        .filter(|series| !series.is_empty())
    {
        name = format!("{series} - {name}");
    }
    if let Some(artist) = item.artists.as_ref().and_then(|artists| artists.first()) {
        name = format!("{artist} - {name}");
    }
    name
}

/// `TaskCompletedLogger` for a failed task: `Error`, the error as the
/// overview, the running time as the short overview.
#[must_use]
pub fn task_failed(
    culture: &str,
    task_name: &str,
    error: Option<&str>,
    running: TimeDelta,
) -> NewActivity {
    let mut activity = entry(
        phrase(culture, "ScheduledTaskFailedWithName", &[task_name]),
        "TaskFailed",
        Uuid::nil(),
    );
    activity.severity = "Error".to_owned();
    activity.overview = Some(error.unwrap_or_default().to_owned());
    activity.short_overview = Some(phrase(
        culture,
        "LabelRunningTimeValue",
        &[&friendly_duration(running)],
    ));
    activity
}

/// `ToUserFriendlyString`: "1 year, 2 days and 5 seconds" (years of 365
/// days, months of 30), seconds when nothing else.
fn friendly_duration(span: TimeDelta) -> String {
    let mut days = span.num_days();
    let mut parts: Vec<(i64, &str)> = Vec::new();
    if days >= 365 {
        parts.push((days / 365, "year"));
        days %= 365;
    }
    if days >= 30 {
        parts.push((days / 30, "month"));
        days %= 30;
    }
    if days >= 1 {
        parts.push((days, "day"));
    }
    let hours = span.num_hours() % 24;
    let minutes = span.num_minutes() % 60;
    let seconds = span.num_seconds() % 60;
    if hours >= 1 {
        parts.push((hours, "hour"));
    }
    if minutes >= 1 {
        parts.push((minutes, "minute"));
    }
    if seconds >= 1 || parts.is_empty() {
        parts.push((seconds, "second"));
    }
    let mut text = String::new();
    let count = parts.len();
    for (index, (value, unit)) in parts.into_iter().enumerate() {
        if index > 0 {
            text.push_str(if index == count - 1 { " and " } else { ", " });
        }
        let plural = if value == 1 { "" } else { "s" };
        text.push_str(&format!("{} {unit}{plural}", thousands(value)));
    }
    text
}

/// `{0:#,##0}`: thousands separated by commas.
fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if value < 0 {
        grouped.insert(0, '-');
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_times_read_as_jellyfin_writes_them() {
        assert_eq!(friendly_duration(TimeDelta::zero()), "0 seconds");
        assert_eq!(friendly_duration(TimeDelta::seconds(1)), "1 second");
        assert_eq!(
            friendly_duration(TimeDelta::seconds(125)),
            "2 minutes and 5 seconds"
        );
        let long = TimeDelta::days(400) + TimeDelta::hours(1);
        assert_eq!(
            friendly_duration(long),
            "1 year, 1 month, 5 days and 1 hour"
        );
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn downloads_name_the_user_item_app_and_device() {
        let user_id = Uuid::from_u128(7);
        let item_id = Uuid::from_u128(9);
        let download = ContentDownload {
            user_id,
            user_name: "ann",
            item_id,
            item_name: "Heat",
            client: Some("Foxden Web"),
            device: None,
        };
        let entry = content_download("en-US", download);
        assert_eq!(entry.name, "ann is downloading Heat");
        assert_eq!(entry.kind, "UserDownloadingContent");
        assert_eq!(entry.user_id, user_id);
        assert_eq!(
            entry.short_overview.as_deref(),
            Some("App: Foxden Web, Device: ")
        );
        assert_eq!(
            entry.item_id.as_deref(),
            Some("00000000000000000000000000000009")
        );
        assert_eq!(entry.severity, "Information");
    }

    #[test]
    fn entries_use_jellyfins_phrases() {
        let session = SessionInfoDto {
            user_name: Some("ann".to_owned()),
            device_name: Some("Pixel".to_owned()),
            remote_end_point: Some("10.0.0.2".to_owned()),
            ..SessionInfoDto::default()
        };
        let started = session_changed("en-US", &session, true).expect("a user");
        assert_eq!(started.name, "ann is online from Pixel");
        assert_eq!(
            started.short_overview.as_deref(),
            Some("IP address: 10.0.0.2")
        );
        assert_eq!(started.kind, "SessionStarted");
        let anonymous = SessionInfoDto::default();
        assert!(
            session_changed("en-US", &anonymous, false).is_none(),
            "no user"
        );
        let media = BaseItemDto {
            name: Some("Pilot".to_owned()),
            series_name: Some("Andor".to_owned()),
            media_type: MediaType::Video,
            ..BaseItemDto::default()
        };
        let play = Playback {
            user_id: Uuid::nil(),
            user_name: "ann",
            device_name: "TV",
            media: &media,
            item_id: None,
        };
        let stopped = playback("en-US", play, false).expect("a video");
        assert_eq!(stopped.name, "ann has finished playing Andor - Pilot on TV");
        assert_eq!(stopped.kind, "VideoPlaybackStopped");
        let braced = BaseItemDto {
            name: Some("Episode {2}".to_owned()),
            ..media.clone()
        };
        let braced_play = Playback {
            media: &braced,
            ..play
        };
        assert_eq!(
            playback("en-US", braced_play, false).expect("a video").name,
            "ann has finished playing Andor - Episode {2} on TV",
            "a value is not formatted again"
        );
        let book = BaseItemDto {
            media_type: MediaType::Book,
            ..media.clone()
        };
        assert!(
            playback(
                "en-US",
                Playback {
                    media: &book,
                    ..play
                },
                false
            )
            .is_none()
        );
    }
}
