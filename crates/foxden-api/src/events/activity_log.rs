//! `add_activity`: Jellyfin's `ActivityManager.CreateAsync`, which stores
//! an entry and tells the activity log listener (`EntryCreated`).

use foxden_db::ActivityEntry;
use foxden_db::NewActivity;
use foxden_model::JfGuid;
use foxden_model::generated::enums::LogLevel;
use foxden_model::generated::objects::ActivityLogEntry;
use uuid::Uuid;

use crate::AppState;
use crate::events::activity_entries;
use crate::events::activity_entries::UserChange;
use crate::events::server_event::ServerEvent;
use crate::events::server_event::UserEvent;
use crate::events::server_events;
use crate::sessions::periodic_subscribers::Delivery;

/// Stores `entry` and tells the subscribed sockets; a failure is logged,
/// as an event consumer's would be.
pub async fn add_activity(state: &AppState, entry: NewActivity) {
    match state.database.activity_log().create(&entry).await {
        Ok(_) => state.feeds.activity_log.notify(state, Delivery::Forced),
        Err(error) => tracing::error!(%error, name = %entry.name, "cannot log the activity"),
    }
}

/// `UserCreatedLogger`, `UserDeletedLogger`, `UserPasswordChangedLogger`.
pub async fn log_user_change(state: &AppState, change: UserChange, user_id: Uuid, user_name: &str) {
    let user = UserEvent {
        user_id: JfGuid::from(user_id),
        user_name: user_name.to_owned(),
    };
    server_events::publish(
        state,
        match change {
            UserChange::Created => ServerEvent::UserCreated(user),
            UserChange::Deleted => ServerEvent::UserDeleted(user),
            UserChange::PasswordChanged => ServerEvent::UserPasswordChanged(user),
        },
    );
    let culture = state.config.server().ui_culture.clone();
    let entry = activity_entries::user_changed(&culture, change, user_id, user_name);
    add_activity(state, entry).await;
}

/// The entry on the wire.
#[must_use]
pub fn entry_dto(entry: ActivityEntry) -> ActivityLogEntry {
    ActivityLogEntry {
        date: entry.date_created.into(),
        id: entry.id,
        item_id: entry.item_id,
        name: entry.name,
        overview: entry.overview,
        severity: entry.severity.parse().unwrap_or(LogLevel::Information),
        short_overview: entry.short_overview,
        r#type: entry.kind,
        user_id: JfGuid::from(entry.user_id),
        // Obsolete; Jellyfin never sets it.
        user_primary_image_tag: None,
    }
}
